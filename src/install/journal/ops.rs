//! File-backed journal operations and entry playback (also a test target, std + winrust-common only).
use std::{fs, io::Write, path::Path};
use winrust_common::{journal::Entry, tf};

/// How much of the journal was written whole: up to and including its last line end. A line is appended and flushed
/// BEFORE the change it describes, so what follows the last line end is a line cut off by a crash or a power loss,
/// and its change was never made. It is not an entry; treating it as damage would lock every later install and,
/// worse, every uninstall out of a journal whose complete lines are all sound.
pub(crate) fn sound_len(text: &str) -> usize {
    text.rfind('\n').map_or(0, |i| i + 1)
}

fn invalid_line(path: &Path, line: usize) -> String {
    let path = path.display();
    tf!("{path}: повреждена строка журнала {line}", "{path}: invalid journal record on line {line}", ja: "{path}: {line} 行目のジャーナル レコードが無効です", pt: "{path}: registro de diário inválido na linha {line}", zh: "{path}：第 {line} 行的日志记录无效", es: "{path}: registro del diario no válido en la línea {line}", de: "{path}: ungültiger Journaleintrag in Zeile {line}", fr: "{path} : enregistrement de journal invalide à la ligne {line}", tr: "{path}: {line} satırında geçersiz günlük kaydı", tw: "{path}：第 {line} 行的異動日誌記錄無效", uk: "{path}: пошкоджений рядок журналу {line}")
}

/// The journal's text and its entries, oldest first. Strict about every complete line: an install must not go on
/// over a journal it cannot read.
fn read_at(file: &Path) -> Result<(String, Vec<Entry>), String> {
    let text = fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let entries = winrust_common::journal::parse_all(&text[..sound_len(&text)]).map_err(|line| invalid_line(file, line))?;
    Ok((text, entries))
}

pub(crate) fn entries_at(file: &Path) -> Result<Vec<Entry>, String> {
    read_at(file).map(|(_, entries)| entries)
}

fn cut(path: &Path, len: u64) -> std::io::Result<()> {
    let f = fs::OpenOptions::new().write(true).open(path)?;
    f.set_len(len)?;
    f.sync_all()
}

fn cut_file(path: &Path, len: u64) {
    let _ = cut(path, len);
}

/// Writes `e` down before the change it describes; a value already in the journal keeps its original.
/// Returns the previous file length when a new line was appended, or `None` when `e` was already present.
fn record_entry(path: &Path, e: Entry) -> Result<Option<u64>, String> {
    let (text, entries) = read_at(path)?;
    if entries.iter().any(|x| x.same(&e)) {
        return Ok(None);
    }
    let line = e.line().ok_or(tf!("не могу сохранить старое значение: {e:?}", "cannot save the old value: {e:?}", ja: "古い値を保存できません: {e:?}", pt: "não foi possível salvar o valor antigo: {e:?}", zh: "无法保存旧值：{e:?}", es: "no se puede guardar el valor anterior: {e:?}", de: "Der alte Wert kann nicht gespeichert werden: {e:?}", fr: "impossible d’enregistrer l’ancienne valeur : {e:?}", tr: "Eski değer kaydedilemiyor: {e:?}", tw: "無法儲存舊值：{e:?}", uk: "не вдалося зберегти старе значення: {e:?}"))?;
    // a cut-off last line goes first: the new line must not be glued to its rest
    let sound = sound_len(&text);
    if sound < text.len() {
        cut(path, sound as u64).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let mut f = fs::OpenOptions::new().append(true).open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let before = f.metadata().map_err(|e| format!("{}: {e}", path.display()))?.len();
    if let Err(e) = writeln!(f, "{line}").and_then(|_| f.sync_all()) {
        drop(f);
        cut_file(path, before);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(Some(before))
}
/// Appends `e` to the journal before running `op`, truncating back to the previous length if `op` fails.
/// A pre-existing entry for the same key or service is never removed when `op` fails.
pub(crate) fn record_and_apply(path: &Path, e: Entry, op: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let before = record_entry(path, e)?;
    let res = op();
    if res.is_err() {
        if let Some(len) = before {
            cut_file(path, len);
        }
    }
    res
}

fn ucpd_soft(name: &str, err: String, on_soft: &mut dyn FnMut(&str, Result<(), String>)) -> Result<(), String> {
    // UCPD denies this cosmetic value: never block uninstall (#299)
    if !name.eq_ignore_ascii_case("SearchboxTaskbarMode") {
        return Err(err);
    }
    on_soft(name, Err(err));
    Ok(())
}

pub(crate) fn restore_with(
    e: &Entry,
    mut run_cmd: impl FnMut(&str, &[&str]) -> Result<(), String>,
    mut read_reg: impl FnMut(&str, &str) -> Result<Option<(String, String)>, String>,
    mut on_soft: impl FnMut(&str, Result<(), String>),
) -> Result<(), String> {
    match e {
        // the change itself may have failed: a value that is not there is already restored
        Entry::Reg { key, name, old: None } => run_cmd("reg", &["delete", key, "/v", name, "/f"]).or_else(|e| {
            if matches!(read_reg(key, name), Ok(None)) {
                Ok(())
            } else {
                ucpd_soft(name, e, &mut on_soft)
            }
        }),
        Entry::Reg { key, name, old: Some((ty, d)) } => run_cmd("reg", &["add", key, "/v", name, "/t", ty, "/d", d, "/f"]).or_else(|e| ucpd_soft(name, e, &mut on_soft)),
        // stripped builds may have lost the service since: nothing to restore
        Entry::Svc { name, mode } => run_cmd("sc.exe", &["config", name, "start=", mode]).or_else(|e| if run_cmd("sc.exe", &["query", name]).is_err() { Ok(()) } else { Err(e) }),
    }
}

/// Puts everything back, newest first. Nothing is taken out of the journal here, so a retry can finish.
pub(crate) fn play_back_with(path: &Path, mut restore_entry: impl FnMut(&Entry) -> Result<(), String>) -> Result<(), String> {
    let errs: Vec<String> = entries_at(path)?.iter().rev().filter_map(|e| restore_entry(e).err()).collect();
    if !errs.is_empty() {
        return Err(errs.join("; "));
    }
    Ok(())
}

/// What is left to read of a journal that may be damaged: every complete line that is an entry, oldest first, and the
/// one-based numbers of the complete lines that are not.
pub(crate) fn readable(text: &str) -> (Vec<Entry>, Vec<usize>) {
    let mut bad = Vec::new();
    let entries = text[..sound_len(text)].split_inclusive('\n').enumerate().filter_map(|(i, line)| {
        let entry = line.strip_suffix('\n').and_then(Entry::parse);
        if entry.is_none() {
            bad.push(i + 1);
        }
        entry
    }).collect();
    (entries, bad)
}

/// Playback for an uninstall, which has to get Windows' parts back whatever state the journal is in: every entry that
/// can be read is restored, newest first, and a damaged line does not stop the rest. Returns the entries that were
/// restored and the numbers of the lines that could not be read (`[0]`: the file itself could not be read). The caller
/// puts Windows' defaults in the place of what those lines held. Err, as in `play_back_with`, when an entry was read
/// but could not be put back: nothing is taken out of the journal, so a retry can finish.
pub(crate) fn play_back_readable(path: &Path, mut restore_entry: impl FnMut(&Entry) -> Result<(), String>) -> Result<(Vec<Entry>, Vec<usize>), String> {
    let (entries, bad) = match fs::read(path) {
        Ok(bytes) => readable(&String::from_utf8_lossy(&bytes)),
        Err(_) => (Vec::new(), vec![0]),
    };
    let errs: Vec<String> = entries.iter().rev().filter_map(|e| restore_entry(e).err()).collect();
    if !errs.is_empty() {
        return Err(errs.join("; "));
    }
    Ok((entries, bad))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const SB_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Search";
    const SH_KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\SearchHost.exe";

    fn temp_journal(content: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("winrust-install-journal-{}-{id}.txt", std::process::id()));
        fs::write(&path, content).unwrap();
        path
    }

    fn reg(key: &str, name: &str, old: Option<(&str, &str)>) -> Entry {
        Entry::Reg { key: key.into(), name: name.into(), old: old.map(|(t, d)| (t.into(), d.into())) }
    }

    #[test]
    fn restore_old_none_soft_warns_for_searchbox_when_ucpd_blocks_delete() {
        let entry = reg(SB_KEY, "SearchboxTaskbarMode", None);
        let mut warnings = Vec::new();
        let res = restore_with(
            &entry,
            |prog, args| {
                assert_eq!(prog, "reg");
                assert_eq!(args, ["delete", SB_KEY, "/v", "SearchboxTaskbarMode", "/f"]);
                Err("ERROR: Access is denied.".into())
            },
            |_, _| Ok(Some(("REG_DWORD".into(), "0".into()))),
            |what, r| warnings.push((what.to_string(), r)),
        );
        assert_eq!(res, Ok(()));
        assert_eq!(warnings, vec![("SearchboxTaskbarMode".into(), Err("ERROR: Access is denied.".into()))]);

        // Also soft-warns when reg_get itself fails to confirm absence, and matches case-insensitively.
        let mut warnings = Vec::new();
        let res = restore_with(
            &reg(SB_KEY, "searchboxtaskbarmode", None),
            |_, _| Err("denied".into()),
            |_, _| Err("read denied".into()),
            |what, r| warnings.push((what.to_string(), r)),
        );
        assert_eq!(res, Ok(()));
        assert_eq!(warnings, vec![("searchboxtaskbarmode".into(), Err("denied".into()))]);
    }

    #[test]
    fn restore_old_none_succeeds_silently_when_value_is_already_absent() {
        let mut warnings = Vec::new();
        for name in ["SearchboxTaskbarMode", "Debugger"] {
            let entry = reg(SB_KEY, name, None);
            let res = restore_with(
                &entry,
                |_, _| Err("not found".into()),
                |_, _| Ok(None),
                |what, r| warnings.push((what.to_string(), r)),
            );
            assert_eq!(res, Ok(()));
        }
        assert!(warnings.is_empty());
    }

    #[test]
    fn restore_old_none_returns_error_for_other_registry_values() {
        let entry = reg(SH_KEY, "Debugger", None);
        let mut warnings = Vec::new();
        let res = restore_with(
            &entry,
            |_, _| Err("access denied".into()),
            |_, _| Ok(Some(("REG_SZ".into(), "cmd.exe /c exit".into()))),
            |what, r| warnings.push((what.to_string(), r)),
        );
        assert_eq!(res, Err("access denied".into()));
        assert!(warnings.is_empty());

        let res = restore_with(
            &entry,
            |_, _| Err("access denied".into()),
            |_, _| Err("query failed".into()),
            |what, r| warnings.push((what.to_string(), r)),
        );
        assert_eq!(res, Err("access denied".into()));
        assert!(warnings.is_empty());
    }

    #[test]
    fn restore_old_some_soft_warns_only_for_searchbox() {
        let mut warnings = Vec::new();
        let res = restore_with(
            &reg(SB_KEY, "SearchboxTaskbarMode", Some(("REG_DWORD", "2"))),
            |prog, args| {
                assert_eq!(prog, "reg");
                assert_eq!(args, ["add", SB_KEY, "/v", "SearchboxTaskbarMode", "/t", "REG_DWORD", "/d", "2", "/f"]);
                Err("denied".into())
            },
            |_, _| panic!("reg_get must not run on old: Some"),
            |what, r| warnings.push((what.to_string(), r)),
        );
        assert_eq!(res, Ok(()));
        assert_eq!(warnings, vec![("SearchboxTaskbarMode".into(), Err("denied".into()))]);

        let mut warnings = Vec::new();
        let res = restore_with(
            &reg(SH_KEY, "Debugger", Some(("REG_SZ", "old.exe"))),
            |_, _| Err("denied".into()),
            |_, _| panic!("reg_get must not run on old: Some"),
            |what, r| warnings.push((what.to_string(), r)),
        );
        assert_eq!(res, Err("denied".into()));
        assert!(warnings.is_empty());
    }

    #[test]
    fn restore_svc_ignores_missing_service_and_propagates_existing_service_error() {
        let entry = Entry::Svc { name: "WSearch".into(), mode: "delayed-auto".into() };
        assert_eq!(
            restore_with(
                &entry,
                |prog, args| {
                    assert_eq!(prog, "sc.exe");
                    if args[0] == "config" { Err("missing".into()) } else { Err("1060".into()) }
                },
                |_, _| panic!("reg_get must not run for svc"),
                |_, _| panic!("soft must not run for svc"),
            ),
            Ok(())
        );
        assert_eq!(
            restore_with(
                &entry,
                |_, args| if args[0] == "config" { Err("denied".into()) } else { Ok(()) },
                |_, _| panic!("reg_get must not run for svc"),
                |_, _| panic!("soft must not run for svc"),
            ),
            Err("denied".into())
        );
    }

    #[test]
    fn record_and_apply_truncates_newly_appended_line_when_op_fails() {
        let path = temp_journal("");
        let entry = reg(SB_KEY, "SearchboxTaskbarMode", None);
        let err = record_and_apply(&path, entry, || {
            assert_eq!(fs::read_to_string(&path).unwrap(), format!("reg|{SB_KEY}|SearchboxTaskbarMode|-\n"));
            Err("ERROR: Access is denied.".into())
        });
        assert_eq!(err, Err("ERROR: Access is denied.".into()));
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn record_and_apply_keeps_prior_entries_when_new_entry_op_fails() {
        let first = format!("svc|WSearch|delayed-auto\nreg|{SH_KEY}|Debugger|-\n");
        let path = temp_journal(&first);
        let err = record_and_apply(&path, reg(SB_KEY, "SearchboxTaskbarMode", None), || {
            assert_eq!(fs::read_to_string(&path).unwrap(), format!("{first}reg|{SB_KEY}|SearchboxTaskbarMode|-\n"));
            Err("denied".into())
        });
        assert_eq!(err, Err("denied".into()));
        assert_eq!(fs::read_to_string(&path).unwrap(), first);

        // A later successful write appends cleanly after the preserved entries.
        record_and_apply(&path, reg(SB_KEY, "SearchboxTaskbarMode", Some(("REG_DWORD", "2"))), || Ok(())).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{first}reg|{SB_KEY}|SearchboxTaskbarMode|REG_DWORD|2\n")
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn record_and_apply_never_deletes_preexisting_entry_when_op_fails() {
        let initial = format!("svc|WSearch|delayed-auto\nreg|{SB_KEY}|SearchboxTaskbarMode|REG_DWORD|2\n");
        let path = temp_journal(&initial);

        // Same registry value (even different casing and new old-value) must not append or truncate on failure.
        let err = record_and_apply(&path, reg(&SB_KEY.to_lowercase(), "searchboxtaskbarmode", None), || {
            assert_eq!(fs::read_to_string(&path).unwrap(), initial);
            Err("denied".into())
        });
        assert_eq!(err, Err("denied".into()));
        assert_eq!(fs::read_to_string(&path).unwrap(), initial);

        // Same service (case-insensitive) must also remain intact on failure.
        let err = record_and_apply(&path, Entry::Svc { name: "wsearch".into(), mode: "disabled".into() }, || {
            Err("sc failed".into())
        });
        assert_eq!(err, Err("sc failed".into()));
        assert_eq!(fs::read_to_string(&path).unwrap(), initial);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn record_and_apply_rejects_unserializable_and_corrupt_journal_before_op() {
        let path = temp_journal("");
        let err = record_and_apply(&path, reg(SH_KEY, "Bad", Some(("REG_BINARY", "00ff"))), || {
            panic!("op must not run when entry cannot be serialized");
        });
        assert!(err.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
        let _ = fs::remove_file(path);

        let corrupt = temp_journal("garbage\n");
        let err = record_and_apply(&corrupt, reg(SH_KEY, "Debugger", None), || {
            panic!("op must not run when journal is corrupt");
        });
        assert!(err.is_err());
        assert_eq!(fs::read_to_string(&corrupt).unwrap(), "garbage\n");
        let _ = fs::remove_file(corrupt);
    }

    #[test]
    fn play_back_runs_newest_first_and_completes_when_searchbox_old_none_soft_warns() {
        let content = format!(
            "svc|WSearch|delayed-auto\nreg|{SH_KEY}|Debugger|-\nreg|{SB_KEY}|SearchboxTaskbarMode|-\n"
        );
        let path = temp_journal(&content);
        let mut order = Vec::new();
        let mut warnings = Vec::new();
        play_back_with(&path, |entry| {
            order.push(entry.clone());
            restore_with(
                entry,
                |prog, args| {
                    if prog == "reg" && args.contains(&"SearchboxTaskbarMode") {
                        Err("ERROR: Access is denied.".into())
                    } else {
                        Ok(())
                    }
                },
                |_, _| Ok(Some(("REG_DWORD".into(), "0".into()))),
                |what, r| warnings.push((what.to_string(), r)),
            )
        })
        .unwrap();
        assert_eq!(order, vec![
            reg(SB_KEY, "SearchboxTaskbarMode", None),
            reg(SH_KEY, "Debugger", None),
            Entry::Svc { name: "WSearch".into(), mode: "delayed-auto".into() },
        ]);
        assert_eq!(warnings, vec![("SearchboxTaskbarMode".into(), Err("ERROR: Access is denied.".into()))]);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn a_line_cut_off_by_a_crash_is_not_an_entry_and_not_damage() {
        let whole = format!("svc|WSearch|delayed-auto\nreg|{SH_KEY}|Debugger|-\n");
        for torn in ["reg|HKCU\\Softw", "r", "reg|HKLM\\X|Y|REG_SZ|half a val"] {
            let path = temp_journal(&format!("{whole}{torn}"));
            assert_eq!(entries_at(&path).unwrap().len(), 2, "{torn}");
            // the next change is written after the last whole line, not glued to the rest of the cut one
            record_and_apply(&path, reg(SB_KEY, "SearchboxTaskbarMode", None), || Ok(())).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), format!("{whole}reg|{SB_KEY}|SearchboxTaskbarMode|-\n"));
            let _ = fs::remove_file(path);
        }
        // a value that is already recorded leaves the file alone, cut line and all
        let path = temp_journal(&format!("{whole}reg|HK"));
        record_and_apply(&path, reg(SH_KEY, "Debugger", None), || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{whole}reg|HK"));
        let _ = fs::remove_file(path);
        assert_eq!((sound_len(""), sound_len("abc"), sound_len("a\nbc"), sound_len("a\n")), (0, 0, 2, 2));
    }

    #[test]
    fn a_damaged_complete_line_still_stops_an_install() {
        let path = temp_journal(&format!("svc|WSearch|delayed-auto\ngarbage\nreg|{SH_KEY}|Debugger|-\n"));
        assert!(entries_at(&path).is_err());
        assert!(play_back_with(&path, |_| panic!("nothing is played back from a journal that cannot be read")).is_err());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn an_uninstall_restores_what_can_be_read_around_damage() {
        let path = temp_journal(&format!("svc|WSearch|delayed-auto\ngarbage\n\nreg|{SH_KEY}|Debugger|-\nreg|HKCU\\Softw"));
        let mut order = Vec::new();
        let (restored, bad) = play_back_readable(&path, |e| {
            order.push(e.clone());
            Ok(())
        }).unwrap();
        assert_eq!(order, vec![reg(SH_KEY, "Debugger", None), Entry::Svc { name: "WSearch".into(), mode: "delayed-auto".into() }]);
        assert_eq!(restored.len(), 2);
        assert_eq!(bad, vec![2, 3], "the cut-off last line is not counted");
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 5, "nothing is taken out of the journal");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn an_uninstall_tries_every_entry_and_reports_what_failed() {
        let path = temp_journal(&format!("svc|WSearch|delayed-auto\nreg|{SH_KEY}|Debugger|-\n"));
        let mut tried = 0;
        let r = play_back_readable(&path, |e| {
            tried += 1;
            if matches!(e, Entry::Reg { .. }) { Err("denied".to_string()) } else { Ok(()) }
        });
        assert_eq!((tried, r), (2, Err("denied".to_string())));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn a_journal_that_cannot_be_read_at_all_is_reported_as_line_zero() {
        let gone = std::env::temp_dir().join(format!("winrust-install-journal-{}-none.txt", std::process::id()));
        let _ = fs::remove_file(&gone);
        assert_eq!(play_back_readable(&gone, |_| panic!("no entries")), Ok((vec![], vec![0])));
        assert_eq!(readable(""), (vec![], vec![]));
    }
}