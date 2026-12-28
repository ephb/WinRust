use crate::allow;
use crate::catalog::{BLOCK, DEF_LOCAL, DEF_PROFILE, DEF_PROGRAMS, HOSTS_BEGIN, HOSTS_END};
use crate::tools::{ps, run};
use std::{
    fs,
    io,
    path::{Path, PathBuf},
};
use winrust_common::{launch, reg, t};

/// Current start mode as `sc config` spells it. None = service missing, or boot/system driver (never touched).
pub(crate) fn start_mode(svc: &str) -> Option<&'static str> {
    winrust_common::svc::start_mode(svc)
}

#[derive(Debug, PartialEq)]
pub(crate) enum Val {
    Missing,
    Dword(u32),
    Other, // a value of another type: not ours to overwrite
}

/// The value now, read natively; HKCU = the signed-in user's (see `reg::user_path`).
pub(crate) fn reg_val(key: &str, value: &str) -> Val {
    let key = reg::user_path(key);
    match reg::get_dword(&key, value) {
        Some(d) => Val::Dword(d),
        None if reg::exists(&key, Some(value)) => Val::Other,
        None => Val::Missing,
    }
}

pub(crate) fn reg_set(key: &str, value: &str, data: u32) -> bool {
    reg::set_dword(&reg::user_path(key), value, data)
}

/// The hosts file, in the system folder Windows reports (not the one the environment names).
pub(crate) fn hosts_path() -> PathBuf {
    PathBuf::from(launch::system32_dir()).join(r"drivers\etc\hosts")
}

/// Task paths (`\Folder\Name`) from `schtasks /query /fo csv /nh`: the first column, quoted.
pub(crate) fn parse_task_names(csv: &str) -> Vec<String> {
    let mut v: Vec<String> = csv.lines().filter_map(|l| l.strip_prefix('"')?.split('"').next().map(str::to_string)).filter(|n| n.starts_with('\\')).collect();
    v.dedup();
    v
}

/// The tasks of this Windows that an entry of `list` stands for (see `allow::task_matches`): exactly those an undo
/// file is allowed to name again.
pub(crate) fn tasks(list: &[&str]) -> Vec<String> {
    let (_, out) = run("schtasks.exe", &["/query", "/fo", "csv", "/nh"]);
    parse_task_names(&out).into_iter().filter(|n| allow::task_matches(n, list)).collect()
}

/// The task as XML; None when there is no such task (or it cannot be read).
pub(crate) fn task_xml(name: &str) -> Option<String> {
    let (ok, xml) = run("schtasks.exe", &["/query", "/tn", name, "/xml"]);
    ok.then_some(xml)
}

/// The task's own Enabled flag (inside <Settings>; triggers carry their own flags).
pub(crate) fn xml_enabled(xml: &str) -> Option<bool> {
    let settings = xml.split("<Settings>").nth(1)?.split("</Settings>").next()?;
    Some(!settings.contains("<Enabled>false</Enabled>"))
}

pub(crate) fn task_enabled(name: &str) -> Option<bool> {
    xml_enabled(&task_xml(name)?)
}

/// The task runs with the highest rights of its user, with no question asked.
pub(crate) fn xml_elevated(xml: &str) -> bool {
    xml.contains("<RunLevel>HighestAvailable</RunLevel>")
}

/// The text of the first `<tag>` element, with the five XML entities put back.
fn xml_text(xml: &str, tag: &str) -> Option<String> {
    let inner = xml.split_once(&format!("<{tag}>"))?.1.split_once(&format!("</{tag}>"))?.0;
    // `&amp;` last: what it gives must not be read as the start of another entity
    Some(inner.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

/// The task is the one debloat registers, and it will run: enabled, without the highest rights, for `user` (a SID)
/// at their logon rights, with exactly one action, and that action is `action` (program, working folder, arguments).
/// A task of that name which somebody else made, changed or switched off is not it: nothing may be switched off in
/// its favour.
pub(crate) fn xml_is_weekly_task(xml: &str, action: &(String, String, String), user: &str) -> bool {
    let is = |tag: &str, want: &str| xml_text(xml, tag).is_some_and(|have| have.trim().eq_ignore_ascii_case(want));
    xml_enabled(xml) == Some(true)
        && !xml_elevated(xml)
        && xml.matches("<Exec>").count() == 1
        && !["<ComHandler", "<SendEmail", "<ShowMessage"].iter().any(|other| xml.contains(other))
        && is("Command", &action.0)
        && is("WorkingDirectory", &action.1)
        && xml_text(xml, "Arguments").is_some_and(|have| have.trim() == action.2)
        && !user.is_empty()
        && is("UserId", user)
}

/// winget (the App Installer package) is installed for this account. Asked of the package list, not looked up along
/// PATH; the script takes nothing from outside.
pub(crate) fn has_winget() -> bool {
    let (ok, out) = ps(HAS_WINGET);
    ok && out.trim() == "present"
}

pub(crate) const HAS_WINGET: &str = "$p=Get-AppxPackage Microsoft.DesktopAppInstaller | Where-Object {$_.PackageFamilyName -eq 'Microsoft.DesktopAppInstaller_8wekyb3d8bbwe'} | Select-Object -First 1; if ($p -and $p.InstallLocation) { 'present' }";

/// A real folder, not a link to one: what is excluded is the folder that is named.
fn plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// Folders where a build reads thousands of files (the download caches of cargo, npm, pip, NuGet, Gradle, Maven) and
/// the game library in Program Files. The profile is the one Windows records for this account, not what the
/// environment says. Steam's libraries are not among them: where they are is read from data any user can write, and
/// Steam leaves the folders themselves writable for everybody.
pub(crate) fn defender_paths() -> Vec<String> {
    let below = |root: Option<PathBuf>, list: &'static [&'static str]| list.iter().filter_map(move |d| Some(root.as_ref()?.join(d))).collect::<Vec<_>>();
    let mut v = below(launch::profile_dir(), DEF_PROFILE);
    v.extend(below(launch::local_app_data_dir(), DEF_LOCAL));
    v.extend(below(Some(PathBuf::from(launch::program_files_dir())), DEF_PROGRAMS));
    let mut seen = std::collections::HashSet::new();
    // only what an undo file may name again is ever excluded
    v.into_iter().filter(|p| plain_dir(p)).map(|p| p.display().to_string()).filter(|p| allow::exclusion_path(p) && seen.insert(p.to_lowercase())).collect()
}

pub(crate) const LIST_EXCLUSIONS: &str = "$p=Get-MpPreference -ErrorAction Stop; $p.ExclusionPath; $p.ExclusionProcess";

/// Current Defender exclusions (paths and processes), lower case. Err when Defender is not running (another antivirus).
pub(crate) fn defender_exclusions() -> Result<Vec<String>, String> {
    let (ok, out) = ps(LIST_EXCLUSIONS);
    if !ok {
        return Err(t!("Microsoft Defender здесь не активен (другой антивирус?): исключать нечего", "Microsoft Defender is not active here (another antivirus?): nothing to exclude", ja: "ここでは Microsoft Defender が動作していません (別のウイルス対策ソフト?)。除外するものはありません", pt: "O Microsoft Defender não está ativo aqui (outro antivírus?): nada a excluir", zh: "此处 Microsoft Defender 未启用（装了其他杀毒软件？）：没有可添加的排除项", es: "Microsoft Defender no está activo aquí (¿otro antivirus?): no hay nada que excluir", de: "Microsoft Defender ist hier nicht aktiv (anderes Antivirenprogramm?): nichts auszuschließen", fr: "Microsoft Defender n’est pas actif ici (un autre antivirus ?) : rien à exclure", tr: "Microsoft Defender burada etkin değil (başka antivirüs mü var?): istisna eklenecek bir şey yok", tw: "Microsoft Defender 在此未啟用（是否安裝了其他防毒軟體？）：無項目可排除", uk: "Microsoft Defender тут не активний (інший антивірус?): виключати нічого").into());
    }
    Ok(out.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect())
}

/// hosts may be in any code page: read and written one char per byte, so nothing of the user's is lost.
pub(crate) fn read_hosts(path: &Path) -> io::Result<String> {
    Ok(fs::read(path)?.into_iter().map(char::from).collect())
}

pub(crate) fn write_hosts(path: &Path, text: &str) -> io::Result<()> {
    let bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
    // protection tools like to make it read-only: that stays so afterwards
    let Some(was) = fs::metadata(path).ok().map(|m| m.permissions()).filter(|p| p.readonly()) else { return fs::write(path, bytes) };
    let mut open = was.clone();
    #[allow(clippy::permissions_set_readonly_false)] // Windows only: the attribute
    open.set_readonly(false);
    fs::set_permissions(path, open)?;
    let done = fs::write(path, bytes);
    let _ = fs::set_permissions(path, was);
    done
}

pub(crate) fn hosts_block() -> String {
    let mut s = format!("{HOSTS_BEGIN}\r\n");
    for d in BLOCK {
        s += &format!("0.0.0.0 {d}\r\n");
    }
    s + HOSTS_END + "\r\n"
}

/// The hosts text without our block (and without the empty line we put before it).
pub(crate) fn strip_block(text: &str) -> String {
    let (Some(a), Some(b)) = (text.find(HOSTS_BEGIN), text.find(HOSTS_END)) else { return text.to_string() };
    if b < a {
        return text.to_string();
    }
    let mut end = b + HOSTS_END.len();
    let rest = &text[end..];
    end += if rest.starts_with("\r\n") { 2 } else { rest.starts_with('\n') as usize };
    let head = text[..a].trim_end_matches(['\r', '\n']);
    let tail = &text[end..];
    if head.is_empty() { tail.to_string() } else { format!("{head}\r\n{tail}") }
}

