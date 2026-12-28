# rust-search (`rs`)

An own Cargo project (not in the workspace): it needs `panic = "unwind"` so that service threads cannot take the process down.
It has its own `target\` and `Cargo.lock`. Test with `cargo test` in this folder or `scripts\check.ps1`.

Installing it **disables Windows Search** and blocks SearchHost. Do not run `rs --serve`, `rs --install` or `rs-launcher` unless a person asked.

## Two programs

- `rs.exe` (`src/main.rs` + `src/{index,ntfs,search,install}.rs`): `rs <term>` searches file names. `rs --serve` keeps the index in memory, follows the USN journal and
  answers queries over one named pipe per NTFS drive. `rs --install` makes the server a SYSTEM scheduled task. Index slot = MFT record number.
- `rs-launcher.exe` (`src/bin/rs-launcher/`): the Alt+Space search card, Run mode, the mod runtime and the mod store window, split into focused submodules (`main`, `state`, `lifecycle`, `launch`, `mods`, `clip`, `inbox`, `hotkeys`, `input`, `wndproc`, `menu`, `purge`, `format`, `ime`, `render_purge`, `render`).

The client side of the pipe is in `common/src/search/`; topbar uses it too. rust-explorer searches one folder with `\u{2}folder\u{2}\u{2}text`
(`search/folder.rs`, answered by `search.rs::list_named`); it walks the folder after that: a hard link is in the index under one of its names only.

| File / folder under `src/` | What |
|---|---|
| `main.rs`, `index.rs`, `ntfs.rs`, `search.rs`, `install.rs` | `rs.exe` named-pipe server, compact MFT index, USN journal tailing, query engine, and scheduled-task install |
| `bin/rs-launcher/` | `rs-launcher.exe` UI, window procedure, input/IME, launch/mods/hotkeys, context menu, purge flow, and GDI/GDI+ rendering |
| `watch.rs` | breaks off a pipe client that sends no request or does not read its answer |
| `profiles.rs` | what the service leaves out of its answers: the other user accounts' profile and Recycle Bin folders |
| `common.rs` | NTFS drive list and helpers shared by both programs |
| `quick.rs` | instant rows above file results: calculator, Windows tools and settings by name |
| `recent.rs` | search history |
| `run.rs`, `run/suggest.rs` | Run mode (Win+R through topbar), history, and suggestion ranking |
| `regsweep.rs` | registry traces of a deleted file: scan, back up to a `.reg`, then delete |
| `mods_rt.rs`, `mods_rt/{dispatch,pace}.rs` | the runtime: `every` / `at` timers, `on` events, hooks, search rows, and text expansion |
| `script.rs`, `script/{host,syntax,engine,errors}.rs`, `script_host.rs` | the Rhai mod language, syntax preprocessor, sandboxed engine, errors in words, and Win32 host bindings |
| `signed.rs` | checks `mods/verified.txt` against `mods/verified.sig` ("checked by a moderator") |
| `checked.rs` | the signed lists at load time (the one built in, the store's last one): a `keyboard` mod runs only as the signed file |
| `store_win.rs`, `store_win/{wnd,paint}.rs` | the mod store window, drawn by hand |
| `apps_win.rs`, `apps_win/{paint,install}.rs` | the WinRust app store window; `install.rs` asks before anything is downloaded |
| `issue_win.rs` | in-app issue reporting dialog |

## What crosses a boundary

- `rs --install` / `--uninstall` run elevated. `main` starts with `launch::clean_own_env()`, and PowerShell is started only through
  `install.rs::ps` (`launch::powershell_command`): the scripts are constants, their data travels in `WINRUST_RS_*` variables.
  Never format a value into a script.
- The service is SYSTEM and answers the one user named by `--allow`. It names files, it never reads them. It leaves out the
  other user accounts' profile folders and Recycle Bin folders (`profiles.rs`); it is no access check of every hit, so folders
  closed by their permissions alone are still named. A server started by hand without `--allow` hides nothing.
- Names come from the disk as it is. `Index::insert` replaces control characters, `\`, `/` and `:` in a name with U+FFFD, so a
  reply line is always one path; the clients here take only lines that are `X:\...` paths (`common.rs::drive_path`).
- A window message can be sent by any program of the user: data for a window waits in an `inbox::Inbox` (or a queue like
  `ANSWER`, `ICONS_DONE`) and the message only wakes the window. Do not pass a pointer in `lParam`.
- Rows get icons without a click. Shortcut-type files outside the user's own Start Menu folders get the icon of their type
  (`ime.rs::plain_icon_ext`): the shell would read the icon's place from the file, and that can be another computer.
- A mod never gets a copy its program marked as private (`clip.rs::mod_clip`); the card's own Ctrl+V does.

## Mods

`.rhai` mods run in a sandbox (`script.rs` and `script/{host,engine}.rs` decide what they may do); `.txt` mods (`common/src/mods.rs`) can run any command.
Everything a mod can reach beyond its own commands, timers and widgets is a permission the install dialog names in words that are true: do not add
a host function without one. `keyboard` (synthetic input) equals running programs and is given only to a mod in the signed list.
The mod store and the app store download nothing while `winrust_common::store::DOWNLOADS_ENABLED` is false.
`mods/index.txt` must list every mod. Files in `mods/` are signed by the owner only after review: do not edit `verified.*` or run `scripts\sign-mods.ps1`.
