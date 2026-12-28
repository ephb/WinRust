//! Bar menu, saved looks, text-file editors, OLED dimming, extra toggles, and reset for rust-settings.

use super::{FLAGS, appdata_dir, read_opt, reload_topbar, write_opt};
use crate::*;
use winrust_common::style as st;

const DIM_STRENGTHS: [u32; 6] = [40, 50, 60, 70, 80, 90];
const DIM_DELAYS: [u32; 5] = [1, 300, 0, 1500, 3000];
const SHOT_TEMPLATE: &str = "# WinRust screenshots.\r\n# folder = D:\\Screenshots\r\nname = Screenshot %Y-%m-%d %H-%M-%S\r\n# Upload:\r\n# url = https://catbox.moe/user/api.php\r\n# file_field = fileToUpload\r\n# field.reqtype = fileupload\r\n";
const HIDE_TRAY_TEMPLATE: &str = "# Tray icons to hide, one per line: exe name (steam.exe) or 32-hex-digit GUID.\r\n# Restart topbar to apply.\r\n";

/// `text` with `key = val` in place of the line the bar takes the key from: the last one with exactly that key
/// (the bar knows lower-case keys only, and a later line wins there). Added at the end when there is none.
pub(super) fn with_kv_line(text: &str, key: &str, val: &str) -> String {
    let mut out: Vec<String> = text.lines().map(str::to_string).collect();
    let is_key = |l: &String| l.trim_start_matches('\u{feff}').trim().split_once('=').is_some_and(|(k, _)| k.trim() == key);
    match out.iter().rposition(is_key) {
        Some(i) => out[i] = format!("{key} = {val}"),
        None => out.push(format!("{key} = {val}")),
    }
    let mut res = out.join("\r\n");
    if !res.ends_with("\r\n") { res.push_str("\r\n"); }
    res
}

fn open_notepad(name: &str, template: &str) {
    let Some(dir) = appdata_dir() else { return };
    let path = dir.join(name);
    if !path.is_file() { let _ = winrust_common::secure::user_write(&path, template.as_bytes()); }
    let notepad = std::path::PathBuf::from(winrust_common::launch::system_program("notepad.exe"));
    let _ = winrust_common::launch::executable_args(&notepad, &[&path.to_string_lossy()]);
}

pub(crate) fn extra_flag_state(id: u8) -> Option<bool> {
    Some(match id {
        60 => read_opt("topbar-preview-glass.txt") != 0,
        61 => read_opt("topbar-dim-idle.txt") != 0,
        62 => st::tray_all(),
        63 => st::alttab_per_monitor(),
        64 => st::floating(),
        65 => winrust_common::settings::native(),
        66 => winrust_common::desktop::primary_only(),
        67 => read_opt("topbar-no-power.txt") == 0,
        68 => read_opt("topbar-primary-only.txt") == 0,
        69 => read_opt("topbar-stick.txt") != 0,
        _ => return None,
    })
}

pub(crate) fn extra_toggle_flag(id: u8) {
    match id {
        60 => write_opt("topbar-preview-glass.txt", (read_opt("topbar-preview-glass.txt") == 0) as u32, 0),
        61 => write_opt("topbar-dim-idle.txt", (read_opt("topbar-dim-idle.txt") == 0) as u32, 0),
        62 => st::set_tray_all(!st::tray_all()),
        63 => st::set_alttab_per_monitor(!st::alttab_per_monitor()),
        64 => st::set_floating(!st::floating()),
        65 => winrust_common::settings::set_native(!winrust_common::settings::native()),
        66 => winrust_common::desktop::set_primary_only(!winrust_common::desktop::primary_only()),
        67 => write_opt("topbar-no-power.txt", (read_opt("topbar-no-power.txt") == 0) as u32, 0),
        68 => write_opt("topbar-primary-only.txt", (read_opt("topbar-primary-only.txt") == 0) as u32, 0),
        69 => write_opt("topbar-stick.txt", (read_opt("topbar-stick.txt") == 0) as u32, 0),
        _ => return,
    }
    reload_topbar(0);
}

pub(super) fn extra_choices(id: u8) -> Option<(Vec<String>, Option<usize>)> {
    match id {
        26 => {
            let cur = match read_opt("topbar-dim-strength.txt") { 0 => 70, v => v };
            Some((DIM_STRENGTHS.iter().map(|s| format!("{s} %")).collect(), DIM_STRENGTHS.iter().position(|&v| v == cur)))
        }
        27 => {
            let labels = vec![
                t!("Сразу", "Immediately", zh: "立即", tw: "立即", es: "Inmediatamente", ja: "すぐ", pt: "Imediatamente", uk: "Одразу", fr: "Immédiatement", de: "Sofort", tr: "Hemen").into(),
                "0.3 s".into(), "0.6 s".into(), "1.5 s".into(), "3 s".into(),
            ];
            let cur = read_opt("topbar-dim-delay.txt");
            Some((labels, DIM_DELAYS.iter().position(|&v| v == cur)))
        }
        _ => None,
    }
}

pub(super) fn extra_choose(id: u8, i: usize) -> bool {
    match id {
        26 => if let Some(&s) = DIM_STRENGTHS.get(i) { write_opt("topbar-dim-strength.txt", if s == 70 { 0 } else { s }, 0); },
        27 => if let Some(&v) = DIM_DELAYS.get(i) { write_opt("topbar-dim-delay.txt", v, 0); },
        _ => return false,
    }
    true
}

pub(crate) fn run_action(hwnd: HWND, id: u8) -> Option<String> {
    match id {
        0 => {
            if let Some(d) = appdata_dir() { let _ = winrust_common::secure::user_remove_file(&d.join("topbar-barmenu.txt")); }
            Some(t!("Меню панели сброшено к порядку Windows 10", "Bar menu reset to Windows 10 order", zh: "任务栏菜单已恢复 Windows 10 顺序", tw: "工作列選單已恢復 Windows 10 順序", es: "Menú de la barra restablecido al orden de Windows 10", ja: "バーメニューを Windows 10 の順序に戻しました", pt: "Menu da barra restaurado para a ordem do Windows 10", uk: "Меню панелі скинуто до порядку Windows 10", fr: "Menu de la barre remis dans l’ordre de Windows 10", de: "Leistenmenü auf Windows-10-Reihenfolge zurückgesetzt", tr: "Çubuk menüsü Windows 10 sırasına döndürüldü").into())
        }
        2 => { open_notepad("topbar-shot.txt", SHOT_TEMPLATE); None }
        3 => { open_notepad("topbar-hide-tray-icons.txt", HIDE_TRAY_TEMPLATE); None }
        30..=45 => { super::barmenu_ui::restore((id - 30) as usize); None }
        4 => {
            if let Some(folder) = sys::pick_folder(hwnd) {
                if let Some(d) = appdata_dir() {
                    let f = d.join("topbar-shot.txt");
                    // what is read here is written back into the user's folder. A file that is there but not read
                    // for certain (another encoding, too long) stays as it is: the template in its place would
                    // throw away the upload address and headers the user wrote
                    let Some(cur) = super::shotfile::to_rewrite(&f, SHOT_TEMPLATE) else {
                        return Some(t!("topbar-shot.txt не в UTF-8 или UTF-16: папка не изменена. Сохраните файл в UTF-8.", "topbar-shot.txt is not UTF-8 or UTF-16: the folder was not changed. Save the file as UTF-8 first.", zh: "topbar-shot.txt 不是 UTF-8 或 UTF-16：未更改文件夹。请先将文件另存为 UTF-8。", tw: "topbar-shot.txt 不是 UTF-8 或 UTF-16：未變更資料夾。請先將檔案另存為 UTF-8。", es: "topbar-shot.txt no está en UTF-8 ni UTF-16: la carpeta no se cambió. Guarde antes el archivo como UTF-8.", ja: "topbar-shot.txt が UTF-8 または UTF-16 ではないため、フォルダーは変更されませんでした。先に UTF-8 で保存してください。", pt: "topbar-shot.txt não está em UTF-8 nem UTF-16: a pasta não foi alterada. Salve antes o arquivo como UTF-8.", uk: "topbar-shot.txt не в UTF-8 або UTF-16: теку не змінено. Спершу збережіть файл у UTF-8.", fr: "topbar-shot.txt n’est ni en UTF-8 ni en UTF-16 : le dossier n’a pas été modifié. Enregistrez d’abord le fichier en UTF-8.", de: "topbar-shot.txt ist weder UTF-8 noch UTF-16: Der Ordner wurde nicht geändert. Speichern Sie die Datei zuerst als UTF-8.", tr: "topbar-shot.txt UTF-8 veya UTF-16 değil: klasör değiştirilmedi. Önce dosyayı UTF-8 olarak kaydedin.").into());
                    };
                    let _ = winrust_common::secure::user_write(&f, with_kv_line(&cur, "folder", &folder).as_bytes());
                }
                return Some(tf!("Папка снимков: {}", "Screenshot folder: {}", zh: "截图文件夹：{}", tw: "截圖資料夾：{}", es: "Carpeta de capturas: {}", ja: "保存先: {}", pt: "Pasta de capturas: {}", uk: "Тека знімків: {}", fr: "Dossier des captures d’écran : {}", de: "Ordner für Bildschirmfotos: {}", tr: "Ekran görüntüsü klasörü: {}", folder));
            }
            None
        }
        5 => {
            let mut list = st::themes();
            let n = (1..).find(|&k| !list.iter().any(|t| t.name == format!("Look {k}"))).unwrap_or(1);
            list.push(st::Theme::current(&format!("Look {n}")));
            st::save_themes(&list);
            Some(tf!("Вид сохранён: Look {}", "Saved look: Look {}", zh: "已保存外观：Look {}", tw: "已儲存外觀：Look {}", es: "Aspecto guardado: Look {}", ja: "外観を保存しました: Look {}", pt: "Aparência salva: Look {}", uk: "Вигляд збережено: Look {}", fr: "Apparence enregistrée : Apparence {}", de: "Design gespeichert: Design {}", tr: "Görünüm kaydedildi: Görünüm {}", n))
        }
        6 => {
            if let Some(d) = appdata_dir() {
                for &(_, f, _) in FLAGS { let _ = winrust_common::secure::user_remove_file(&d.join(f)); }
                for f in [
                    "topbar-island.txt", "topbar-island-quiet.txt", "topbar-island-notch.txt", "topbar-island-rest.txt",
                    "topbar-island-slim.txt", "topbar-island-keep-open.txt", "topbar-island-alert-size.txt", "topbar-island-speed.txt",
                    "topbar-island-delay.txt", "topbar-hide-delay.txt", "topbar-navigation-icon-px.txt", "topbar-tray-icon-px.txt",
                    "topbar-app-icon-px.txt", "topbar-spacing.txt", "topbar-attention.txt", "topbar-indicator-style.txt",
                    "topbar-font-percent.txt", "topbar-widget-cpu.txt", "topbar-start-recent.txt", "topbar-power-order.txt",
                    "topbar-preview-delay.txt", "topbar-group-click.txt", "topbar-mid-click.txt", "topbar-drag-cancel.txt",
                    "topbar-shot-color-rgb.txt", "topbar-shot-hint.txt", "topbar-shot-format.txt", "topbar-shot-quality.txt",
                    "topbar-prtsc-region.txt", "topbar-shot-no-clipboard.txt", "topbar-shot-no-file.txt", "bar-clock.txt",
                    "topbar-barmenu.txt", "topbar-preview-glass.txt", "topbar-dim-idle.txt", "topbar-dim-strength.txt",
                    "topbar-dim-delay.txt", "topbar-no-power.txt", "topbar-primary-only.txt", "topbar-stick.txt",
                    "topbar-second-no-widgets.txt", "topbar-island-all-screens.txt", "topbar-alttab-pointer.txt",
                    "topbar-record-mic.txt", "topbar-start-program.txt", "topbar-flat.txt",
                ] {
                    let _ = winrust_common::secure::user_remove_file(&d.join(f));
                }
            }
            st::reset_all();
            if !super::enhancements::reset() {
                reload_topbar(0);
                return Some(t!("Не удалось сбросить часть модификаций", "Some enhancements could not be reset", tw: "部分增強功能無法重設", fr: "Certaines améliorations n’ont pas pu être réinitialisées", de: "Einige Erweiterungen konnten nicht zurückgesetzt werden", tr: "Bazı iyileştirmeler sıfırlanamadı").into());
            }
            reload_topbar(0);
            Some(t!("Настройки панели сброшены", "Topbar settings reset to defaults", zh: "任务栏设置已恢复默认", tw: "工作列設定已恢復預設", es: "Configuración restablecida", ja: "設定を既定値に戻しました", pt: "Configurações restauradas", uk: "Налаштування панелі скинуто", fr: "Réglages de Topbar réinitialisés", de: "Topbar-Einstellungen zurückgesetzt", tr: "Topbar ayarları varsayılana döndürüldü").into())
        }
        10..=25 => {
            if let Some(th) = st::themes().get((id - 10) as usize) {
                th.apply();
                reload_topbar(0);
                return Some(tf!("Применён вид: {}", "Applied look: {}", zh: "已应用外观：{}", tw: "已套用外觀：{}", es: "Aspecto aplicado: {}", ja: "外観を適用しました: {}", pt: "Aparência aplicada: {}", uk: "Застосовано вигляд: {}", fr: "Apparence appliquée : {}", de: "Design angewendet: {}", tr: "Görünüm uygulandı: {}", th.name));
            }
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_line_replaces_existing_or_appends() {
        let s = "# comment\r\nfolder = C:\\Old\r\nname = Shot\r\n";
        assert_eq!(with_kv_line(s, "folder", "D:\\New"), "# comment\r\nfolder = D:\\New\r\nname = Shot\r\n");
        assert!(with_kv_line("name = Shot\r\n", "folder", "D:\\New").contains("folder = D:\\New"));
        // the line the bar reads: the last one, lower case; a comment and another spelling are not it
        assert_eq!(with_kv_line("folder = A\n# folder = B\nFolder = C\nfolder = D\nname = n\n", "folder", "E"), "folder = A\r\n# folder = B\r\nFolder = C\r\nfolder = E\r\nname = n\r\n");
        assert_eq!(with_kv_line("Folder = C\n", "folder", "E"), "Folder = C\r\nfolder = E\r\n");
    }
}
