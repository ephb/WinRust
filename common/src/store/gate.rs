//! The one switch for the mod store and the app store of this build, and where they would read from.
use crate::t;

/// While this is false nothing is listed, downloaded or installed from a store: no catalog, no deny list, no mod file,
/// no manifest, no app. Mods already in `%APPDATA%\WinRust\mods` keep working and can be removed. The download,
/// checksum and unpacking code stays compiled for the day the catalogs are signed; every entry point asks `check()`.
pub const DOWNLOADS_ENABLED: bool = false;

/// The repository the stores read from: this fork, never another project's.
pub const REPO: &str = "ephb/WinRust";

/// What a store answers while `DOWNLOADS_ENABLED` is false.
pub fn downloads_disabled() -> String {
    t!("Магазин отключён в этой сборке. Установленные моды продолжают работать.", "The store is disabled in this build. Installed mods keep working.", ja: "このビルドではストアが無効になっています。インストール済みの MOD は動作します。", pt: "A loja está desativada nesta compilação. Os mods instalados continuam funcionando.", zh: "此版本已禁用商店。已安装的模组仍可使用。", cs: "Obchod je v tomto sestavení vypnutý. Nainstalované mody fungují dál.", es: "La tienda está desactivada en esta compilación. Los mods instalados siguen funcionando.", de: "Der Store ist in diesem Build deaktiviert. Installierte Mods funktionieren weiter.", fr: "La boutique est désactivée dans cette version. Les mods installés continuent de fonctionner.", tr: "Mağaza bu derlemede devre dışı. Yüklü modlar çalışmaya devam eder.", tw: "此組建已停用商店。已安裝的模組仍可使用。", ko: "이 빌드에서는 스토어가 비활성화되어 있습니다. 설치된 모드는 계속 작동합니다.", uk: "Магазин вимкнено в цій збірці. Встановлені моди працюють далі.").into()
}

/// Ok while the stores may download; else the text to show. Asked first by everything that would reach the network
/// for a store or write what it downloaded.
pub fn check() -> Result<(), String> {
    if DOWNLOADS_ENABLED { Ok(()) } else { Err(downloads_disabled()) }
}

/// A process with administrator rights does not install or remove store content: those are plain file operations in
/// the user's profile, where a planted link would be followed with its rights.
pub(super) fn not_elevated() -> Result<(), String> {
    if crate::secure::elevated() { Err("not available to an elevated process".into()) } else { Ok(()) }
}
