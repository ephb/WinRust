# common (`winrust-common`)

Code shared by every program and by the installer. Look here before writing a helper: process, registry, service, window, search and
MFT code usually exists. Test with `scripts\check.ps1 -p winrust-common`.

Use it with `#[macro_use] extern crate winrust_common;` at the crate root.

## Texts

- `t!(ru, en, ja: .., pt: .., zh: .., ..)` is a text in the current language; `tf!` is `format!` with the same arms (checked at compile time).
  A language without its arm shows English.
- Languages: en, ru, ja, pt, zh, cs, es, de, fr, tr, zh-TW (`tw:`), ko, uk. The list is `Lang` in `src/i18n.rs` (re-exported from `src/lib.rs`); the choice is in `%ProgramData%\WinRust\lang.txt`.
- `lang!()` and `en!()` return Russian under `cfg!(test)`, so unit tests keep Russian expectations. Use them, not `lang()`, in code that has tests.
- Static tables of texts go through `tables.rs` (keyed by the English text; exempt from ADR-0001 line limits as a lookup data table).

## Modules

| Path under `src/` | What |
|---|---|
| `lib.rs`, `i18n.rs` | crate root, i18n macros, `Lang` / `lang.txt` switching, `utf8_console`, shared small helpers |
| `style/` | UI style (`style.txt`), cache, bar/palette/glass/themes/backdrop/fonts, light or dark popup menus, Windows-looks colours, the 98 / 7 bevels and gloss (`mod.rs`, `storage.rs`, `cache.rs`, `bar.rs`, `palette.rs`, `glass.rs`, `themes.rs`, `backdrop.rs`, `corners.rs`, `fonts.rs`, `menus.rs`, `windows_looks.rs`, `classic.rs`, `win10.rs`). `style()` is what this program shows (`own.rs`: rust-explorer can have its own), `bar_style()` what the bar shows |
| `shortcuts/` | centralized keyboard shortcut registry (`%APPDATA%\WinRust\shortcuts.txt`), `get`/`cached`/`reload`, conflict checks (`mod.rs`, `catalog.rs`, `store.rs`). Guide: `docs/agents/shortcuts.md` |
| `install/`, `store/` | WinRust install/update/stale-copy helpers (`install/{mod,updates,stale}.rs`) and Store package index/install (`store/{mod,index,install}.rs`) |
| `reg.rs`, `startup.rs`, `svc.rs`, `proc.rs` | registry, Run/StartupApproved helpers, services, processes without starting `reg.exe` / `sc.exe` / PowerShell |
| `journal.rs` | format of the installer's change journal (old value first); pure, with tests |
| `mft.rs`, `mft_walk.rs`, `mft_runs.rs` | NTFS MFT reader and data-run decoding, directory-walk fallback for ReFS/other file systems (rust-search, wiztree, rs-du) |
| `search/`, `apps/`, `content/`, `extract.rs` | rust-search pipe client and exclusion/pin rules (`search/{mod,rules}.rs`; `folder.rs` = names inside one folder), Start Menu / AppsFolder catalog (`apps/{mod,shell}.rs`, feature `apps`), search inside files (`content/{mod,stamp,cache}.rs`), text extraction (`extract.rs`; `extract/ooxml.rs` Office files with their work limits, `extract/sandbox.rs` the low-rights process Windows' document filters run in, `extract/budget.rs` the memory shared by the search threads) |
| `power_mode.rs` | Windows' power mode (efficiency / balanced / performance), the undocumented overlay calls |
| `launch/`, `settings/`, `power.rs`, `desktop.rs`, `fg.rs`, `place.rs` | shell-less versions of what Explorer normally does (`launch/{mod,paths}.rs`, `settings/{mod,explorer}.rs`). `launch/folders.rs`: the system's and the account's folders asked of Windows, never of the environment (`program_data_dir`, `system_drive`). `launch/env.rs`: the environment of this process and of what it starts with its own rights (`clean_own_env`, `clean_command`, `powershell_command`, `clean_env`) |
| `window_list.rs`, `bar_displays.rs` | which windows and displays the bar and Alt+Tab use (pure rules) |
| `numbers.rs` | commas and percents as typed into the two calculators (wintools, rust-search) |
| `files.rs`, `wallpaper.rs` | file-manager commands subset, age-aware Temp cleaning (`clean_dir`), the desktop wallpaper bitmap |
| `msg.rs` | `msg::next`: GetMessageW for every message loop. Never write `GetMessageW(..) > 0`: a UAC prompt can fail one call and end the program (#1533) |
| `frames.rs` | `frames::next(h, id)`: one `WM_TIMER` after the next screen frame. Use it for animation instead of a 15 / 16 ms `SetTimer` |
| `quiet.rs` | the "Do not disturb" switch shared by the bar and the notification centre |
| `secure/` | what privileged code needs next to files a user controls: `elevated()` (by token), link-safe file operations (`Dir`, `write`, `append`, `remove_dir_all`, the `user_*` variants), `MachineDir::harden` for a `%ProgramData%` folder, `read_admin_owned` (`mod.rs`, `token.rs`, `nt.rs`, `ntpath.rs`, `dir.rs`, `raw.rs`, `acl.rs`, `shared.rs`). An open never waits for another handle's opportunistic lock (`nt::busy`), and a handle that changes an existing file does not share deletion |
| `crash.rs` | `log_panics(name)`, first in `main`: writes a panic to `%LOCALAPPDATA%\WinRust\<name>-crash.log` |
| `vulkan.rs` | `crashed()`: a Vulkan driver crashed one of our programs before, so rust-glass draws without Vulkan (#1727); notes such a crash in `%LOCALAPPDATA%\WinRust\vulkan-crash.txt` |
| `mods.rs` | `.txt` mods (see `mods/README.md`) |
| `edits.rs` | Ctrl+Backspace for a plain `EDIT` field, which would type a small box instead |
| `brightness.rs` | brightness of the built-in panel |
| `mem.rs`, `eco.rs`, `audio.rs`, `utf16.rs` | memory lists, efficiency mode, Core Audio (feature `audio`), UTF-16 rules |
| `dwrite/` | shared DirectWrite + Direct2D text rendering and measurement onto GDI DCs (`mod.rs`, `engine.rs`, `render.rs`, feature `dwrite`), with GDI fallback; `draw_runs` for many texts in one pass |

## Rules

- Keep modules free of window and program state: they are used by several exes.
- Logic with no Windows call stays pure and gets a test in the same file.
- A program reads its arguments with `launch::args()`: `std::env::args()` panics on a file name with half a surrogate pair.
- Code that may run elevated or as SYSTEM takes system folders and tools from `launch` (`system32_dir`, `program_data_dir`, `system_program`, `system_tool`), never from the environment; asks `secure::elevated()`, never `IsUserAnAdmin`; and writes, renames or deletes inside a user-writable tree only through `secure` (the profile: `secure::user_write` and friends, `%ProgramData%\WinRust`: `style::write_file`). A plain `std::fs` write by path there follows a planted link.
- What an elevated program starts goes through `launch` (`program`, `executable_args`, `url`): it gets the desktop user's token or is not started.
- What it starts with its own rights gets a clean environment (`launch/env.rs`): a tool of Windows through `launch::clean_command`, PowerShell through `launch::powershell_command` with a constant script (data goes in `WINRUST_*` variables), an exe of ours through `launch::clean_env`. A program that may run elevated calls `launch::clean_own_env()` first thing in `main`.
- A line of a search service's reply is used only after `search::drive_path` / `path_on` / `path_below` (`search/reply.rs`); a length from a file's version resource only through `utf16::units_at`.
- A new public module is added to `src/lib.rs`; a Cargo feature is used only when a dependency is heavy (`audio`, `dwrite`, `apps`, `radios`).
