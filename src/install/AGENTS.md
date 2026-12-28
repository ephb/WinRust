# src/install

What each plugin changes in Windows and how that is undone. Used by the window and the command line, so both do the same thing.
**Changing this code changes real systems**: read `docs/agents/gotchas.md` first and do not run `install`, `uninstall`, `update` or
`rollback` unless a person asked. To see what a plugin touches: `scripts\install-touches.ps1 <plugin>` or
`plugin-launcher install <plugin> --dry-run --json`.

| File | What |
|---|---|
| `mod.rs` | helpers (`out`, `run`, `soft`, `log`, `reg_dword`, `reg_str`), the embedded payload (`with_payload`), `install_plugin`, `uninstall_plugin`, `rollback` |
| `journal.rs` | `Journal`: writes the old value down before every change (`set_reg`, services, files); uninstall replays it |
| `session.rs` | whose HKCU to write when UAC was answered by another administrator; `user_profile()`, per-user tasks (always normal rights) |
| `rights.rs` | no standing elevation: removes the highest-run-level tasks and the SYSTEM update task of older installs |
| `checks.rs` | pure checks: profile path from the registry, PowerShell quoting, System Restore state, the self-removal command (test target) |
| `links.rs`, `start_menu.rs` | shortcut files made in memory and written through the folder's handle (test target); the Start Menu shortcuts. No script and no plain path |
| `restore_point.rs` | the restore point of an install run (`launch::powershell_command`); a switched-off System Restore is one log line |
| `sweep.rs` | what a full rollback takes along (`%ProgramData%\WinRust`, the installed copy of the installer) and what it names as kept |
| `helper.rs` | runs the exes that undo their own changes; falls back to the copy in the payload |
| `put.rs` | puts an unpacked exe into place: staged next to it, then one rename (test target) |
| `search.rs` | rust-search: service task, Alt+Space launcher, disables Windows Search unless its switch (`KeepWindowsSearch`) keeps it |
| `taskmgr.rs` | rtaskmgr-win32: IFEO Debugger for `taskmgr.exe`, rs-du next to it |
| `topbar.rs` | topbar, reshell hotkeys, PowerShell profile block (`profile.ps1`, edited by a PowerShell with the user's token) |
| `spotify.rs` | View Bar Spotify, an opt-in component: the only files kept in a user's profile |
| `explorer/` | rust-explorer as folder handler and (with rs-shell) shell (`mod.rs`, `service_trim.rs`, `folder_bindings.rs`, `folder_backup.rs`, `service_control.rs`, `service_state.rs`, `dword_snapshot.rs`, `guests.rs`) |
| `tools/` | wiztree, photoview, rust-settings, debloat, purge, wintools (`mod.rs` shared helpers, `wintools.rs`, `apps.rs`) |
| `trial.rs` | topbar trial: runs for a while, then the taskbar is put back |

## Rules

- Save the old value in the journal **before** you write a new one (`Journal::set_reg` and friends). A change with no journal entry cannot be undone.
- An install that fails on a first install is rolled back by `install_plugin`; on an update it must leave the working copy alone.
- Non-fatal problems go to `soft(what, result)`: they become a warning count and a line in `install.log`.
- The installer is elevated. Anything a user could write (temp folders, a user-owned journal) must not decide what runs as SYSTEM:
  the payload is unpacked under Program Files and the journal lives there too.
- Never open a path inside a user's profile (or `%TEMP%`) with `std::fs` from here: every folder on the way is the user's to
  replace with a link. Use `winrust_common::secure` (`spotify.rs` shows how), or do the work in a process started with the
  user's token (`launch::executable_args`, as the PowerShell profile edit does). `%ProgramData%\plugin-launcher` is used
  only through `log_dir()`, which makes it an administrators' folder first.
- A program started with the installer's own rights goes through `elevated_command` (or `out` / `run` / `helper`): its environment is
  cleaned first (`winrust_common::launch::clean_env`). PowerShell only through `launch::powershell_command`, with a constant script.
- No task with the highest run level, and nothing started with the installer's rights that the user did not ask for:
  `user_task` registers with normal rights only, programs are started through `winrust_common::launch`.
- An uninstall takes the redirects (IFEO `Debugger` values, the shell) back first and reports what else failed at the end.
  It must not return early while Notepad, regedit, Task Manager or the shell still depend on an exe of ours.
- Reverse install order matters in `rollback`: rust-explorer (which switched Explorer off) goes before topbar.
- Pure logic that can be tested goes in its own file with a `[[test]]` entry in the root `Cargo.toml` (only `std` and `t!`/`tf!` inside).
- A new plugin: file here, `mod`/`pub(crate) use` lines in `mod.rs`, entry in `PLUGINS` (`src/main.rs`), `targets()` and (if `bulk: true`) `plugin_files()` in `src/update/release_targets.rs`.
