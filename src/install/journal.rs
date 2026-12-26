//! A plugin's change journal on disk (format and tests: common/src/journal.rs, file ops and playback tests: journal/ops.rs).
//! Lives in Program Files (admin-only): the elevated uninstall replays it, so a file a user could plant or edit would be a way to write any HKLM value.
use crate::*;
pub(crate) use i18n::journal::{Entry, svc_mode};

mod ops;

pub(crate) struct Journal(PathBuf);

pub(crate) fn svc_key(name: &str) -> String {
    format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{name}")
}

/// A value as the journal stores it: (type, data), DWORD data in decimal. None = no such value.
/// Err = the value may be there but could not be read: taken for absent, uninstall would delete it.
pub(crate) fn reg_get(key: &str, name: &str) -> Result<Option<(String, String)>, String> {
    let path = i18n::reg::user_path(key);
    let o = match out("reg", &["query", key, "/v", name]) {
        Ok(o) => o,
        Err(e) if i18n::reg::exists(&path, Some(name)) => return Err(e),
        Err(_) => return Ok(None),
    };
    let bad = || format!("reg query {key} /v {name}: {}", o.trim());
    let (ty, d) = i18n::reg::value(&o).ok_or_else(bad)?;
    // text is read natively: reg.exe prints it in the OEM code page, which garbles anything but Latin letters
    let d = if ty == "REG_DWORD" { i18n::reg::dword(&o).ok_or_else(bad)?.to_string() } else { i18n::reg::get_text(&path, name).unwrap_or_else(|| d.to_string()) };
    Ok(Some((ty.to_string(), d)))
}

impl Journal {
    fn at(plugin: &str) -> Journal {
        Journal(program_files().join(r"WinRust\journal").join(format!("{plugin}.txt")))
    }

    /// `plugin`'s journal for an uninstall, whatever state the file is in: `open` refuses a damaged one, and an
    /// uninstall is the one thing that must not be refused. Only `undo_readable` and `discard` make sense on it.
    pub(crate) fn for_undo(plugin: &str) -> Journal {
        Journal::at(plugin)
    }

    /// Puts everything back for an uninstall, and goes on past damage: every entry that can be read is restored. Returns
    /// those entries and the lines that could not be read (see `ops::play_back_readable`). With none of the latter the
    /// journal is deleted; otherwise it stays until the caller has put Windows' defaults in their place and calls `discard`.
    /// Err when an entry could not be restored: the journal stays for a retry.
    pub(crate) fn undo_readable(&self) -> Result<(Vec<Entry>, Vec<usize>), String> {
        let (restored, unread) = ops::play_back_readable(&self.0, restore)?;
        if unread.is_empty() {
            self.discard();
        }
        Ok((restored, unread))
    }

    pub(crate) fn discard(&self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir(self.0.parent().unwrap()); // only when empty
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// Opens `plugin`'s journal. A missing one starts with `legacy()`: what a launcher from before the journal changed.
    pub(crate) fn open(plugin: &str, legacy: impl FnOnce() -> Vec<Entry>) -> Result<Journal, String> {
        let j = Journal::at(plugin);
        match fs::metadata(&j.0) {
            Ok(_) => {
                ops::entries_at(&j.0)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir_all(j.0.parent().unwrap()).map_err(|e| e.to_string())?;
                let text: String = legacy().iter().filter_map(Entry::line).map(|l| l + "\n").collect();
                let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&j.0)
                    .map_err(|e| format!("{}: {e}", j.0.display()))?;
                f.write_all(text.as_bytes()).and_then(|_| f.sync_all())
                    .map_err(|e| format!("{}: {e}", j.0.display()))?;
            }
            Err(e) => return Err(format!("{}: {e}", j.0.display())),
        }
        Ok(j)
    }

    pub(crate) fn set_reg(&self, key: &str, name: &str, ty: &str, data: &str) -> Result<(), String> {
        let entry = Entry::Reg { key: key.into(), name: name.into(), old: reg_get(key, name)? };
        ops::record_and_apply(&self.0, entry, || run("reg", &["add", key, "/v", name, "/t", ty, "/d", data, "/f"]))
    }

    pub(crate) fn set_svc(&self, name: &str, mode: &str) -> Result<(), String> {
        let k = svc_key(name);
        let old = svc_mode(reg_dword(&k, "Start"), reg_dword(&k, "DelayedAutostart")).ok_or(tf!("служба {name}: неизвестный тип запуска", "service {name}: unknown start type", ja: "サービス {name}: 開始の種類が不明です", pt: "serviço {name}: tipo de início desconhecido", zh: "服务 {name}：未知的启动类型", es: "servicio {name}: tipo de inicio desconocido", de: "Dienst {name}: unbekannter Starttyp", fr: "service {name} : type de démarrage inconnu", tr: "servis {name}: bilinemeyen başlangıç tipi", tw: "服務 {name}：未知的啟動類型", uk: "служба {name}: невідомий тип запуску"))?;
        ops::record_and_apply(&self.0, Entry::Svc { name: name.into(), mode: old.into() }, || run("sc.exe", &["config", name, "start=", mode]))
    }

    /// Puts everything back while the plugin stays installed. The journal stays too, empty: a missing one would be taken
    /// for an install by a launcher from before the journal and be filled with Windows' defaults (`open`).
    pub(crate) fn give_back(&self) -> Result<(), String> {
        ops::play_back_with(&self.0, restore)?;
        fs::write(&self.0, "").map_err(|e| format!("{}: {e}", self.0.display()))
    }

}

fn restore(e: &Entry) -> Result<(), String> {
    ops::restore_with(e, run, reg_get, soft)
}
