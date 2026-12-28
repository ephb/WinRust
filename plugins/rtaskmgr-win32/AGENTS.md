# rtaskmgr-win32

The task manager (`Task manager.exe` in the payload). Installed as an IFEO Debugger for `taskmgr.exe`, so every start of Windows'
Task Manager opens this one. It runs with the rights it was started with; administrator rights come only through the UAC prompt of
"Restart as administrator" (`sys::relaunch_as_admin`), never through a scheduled task. Code here may run elevated: system folders come from
`winrust_common::launch`, not from the environment. Test with `scripts\check.ps1 -p rtaskmgr-win32`. User docs: `README.md`. Most source comments are in Russian.

| File under `src/` | What |
|---|---|
| `main.rs`, `events.rs` | entry point, ETW self-check, and Win32/NWG event loop bindings |
| `app/` (`mod`, `layout`, `mouse`, `clicks`, `columns`, `keyboard`, `menus`, `actions`, `row_actions`, `lifecycle`) | the window: UI state, layout, input, menus, actions, and lifecycle |
| `model/` (`mod`, `rows`, `build`, `order`) | pages, columns, table rows, per-page row construction, and which columns are shown in what order (cells, sort and widths keep the index in `columns()`) |
| `data/` (`mod`, `gather`, `slow`, `cpu`, `refresh`, `warm`, `hints`) | system data: processes, services, startup, history, rules, and diagnostic hints; `gather` is the slow polling (a thread of its own per tick) with `slow` for what is read every few seconds (services, titles, GPU temperature), `cpu` computes CPU usage from kernel counters and `GetProcessTimes`, `refresh` puts its result into `Data` on the UI thread |
| `draw/` (`mod`, `table`, `overlays`, `perf_view`, `perf_layout`, `perf_items`), `ui/` (`mod`, `canvas`) | painting each page (GDI); theme, fonts, and drawing primitives |
| `perf/` (`mod`, `disk`, `gpu`, `sysinfo`), `gpu.rs`, `hw/` (`mod`, `mem`, `disk`, `gpu`), `net.rs` | PDH counters and static system info; GPUs through DXGI/D3DKMT; SMBIOS, disk, NVML; per-process network through an ETW session |
| `res.rs` | icons, description and publisher of exes (background thread, cached) |
| `startup/` (`mod`, `sources`, `apps`, `manifest`, `boot_log`) | Run keys, Startup folders, Store apps (`manifest`: the checked read of a package's `AppxManifest.xml`), scheduled tasks, services, StartupApproved toggle, and boot log impact |
| `boost/` (`mod`, `profiles`, `shell`) | the "Boost" page: Game / Work profiles, memory cache, extra shell processes |
| `suspect.rs` | hints about suspicious processes: attention hints, not an antivirus |
| `restart.rs` | "Restart" for the shell's explorer.exe: when it is offered, end and start again in the background |
| `store.rs` | settings, rules and history as plain text under `%APPDATA%\rtaskmgr`; elevated, that folder is untrusted: link-safe reads and writes only, and the rules come from `trusted.rs` |
| `trusted.rs` | the files an elevated instance obeys (`profile.txt`, `autopurge.txt`, `rtaskmgr-rules.txt` in `%ProgramData%\WinRust`): read only as administrators' files in an administrators' folder |
| `sys/` (`mod`, `process`, `launch`, `run`, `diag`, `desktops`) | thin Win32 wrappers: services, priority, cores, suspend, elevation/launch, diagnostics, and virtual desktops; `run` is "Run new task" (elevated: the session user's token unless administrator rights are asked for in the dialog) |
| `single.rs`, `typeahead.rs` | one instance only; letter input on a list |

`rs-du.exe` (the disk cleaner, `plugins/rs-du`) is installed next to it.
