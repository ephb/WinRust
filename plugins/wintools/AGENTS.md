# wintools

One exe (`wintools.exe`) that holds Notepad, Calculator, Registry Editor, Event Viewer, Device Manager, Disk Management, the media
player and the notification card; the first argument picks the tool (`wintools <notepad|calc|regedit|events|devices|disks|player|notify> [args]`).
The installer also registers it as the stand-in for the Windows programs through IFEO (`redirect.rs`; `mmc.exe` only for
eventvwr/devmgmt/diskmgmt.msc, the rest passes through).
Test with `scripts\check.ps1 -p wintools`.

Disk and registry tools change a real system: `disks/` formats and deletes partitions, `regedit/` and `regperm.rs` write the
registry. Do not run those paths to try a change; test pure logic only. Every registry delete is backed up to a `.reg` first, and
every permission change to a text file with the key's old descriptor: keep that. An elevated editor keeps these copies in
`%ProgramData%\WinRust-regedit-backups` (administrators only), an unelevated one in `%LOCALAPPDATA%\WinRust\regedit-backups`.

| File under `src/` | What |
|---|---|
| `main.rs` | argument dispatch; tool order = icon resource ids in `app.rc` |
| `gui/` | the Win32 wrappers every tool uses: window, controls (`controls.rs`), dialogs (`dialogs.rs`) |
| `theme/`, `anim.rs`, `draw.rs`, `look_order.rs` | painting in the style from `common::style` (`theme/mod.rs`, `theme/paint.rs`); motion; hand-painted surfaces; RichEdit look order |
| `notepad/`, `richedit.rs` | tabbed RichEdit editor (`mod.rs`, `actions.rs`, `codec.rs`, `conflict.rs`, `context.rs`, `face.rs`, `moves.rs`, `place.rs`, `state.rs`, `tabs.rs`, `wrap.rs`) and the declarations `windows-sys` lacks |
| `calc/` | standard, scientific, programmer, converter (`mod.rs`, `eval.rs`, `keys.rs`: what the buttons type, `num.rs`: whole numbers kept exact, `ui.rs`) |
| `regedit/`, `regsearch.rs`, `regperm.rs` | registry editor (`mod.rs`, `ops.rs`, `value.rs`, `multi.rs`, `address.rs`: the path field, `context.rs`: the right-click menu), search, permissions |
| `events.rs`, `events/copy.rs`, `events/message.rs` | event log viewer, an event on the clipboard and the right-click menu, the publisher's text of an event |
| `devices.rs`, `devices/menu.rs`, `disks/` | Device Manager and its right-click menu, Disk Management (`disks/mod.rs`, `disks/ops.rs`, `disks/guard.rs`: the partitions that are never changed, the picture in `disks/map.rs`) |
| `player/` | audio and video through Media Foundation (MFPlay): `mod.rs`, `gdip.rs`, `icons.rs`, `layout.rs`, `media.rs`, `paint.rs`, `playlist.rs`, `state.rs`, `wndproc.rs` |
| `notify/` | `notify <title> <text> [--open <file or link>]` card and history (`mod.rs`, `centre.rs`, `history.rs`, `toast.rs`) |
| `redirect.rs` | standing in for Windows programs (IFEO) |
| `userdata.rs` | the small kept files in `%LOCALAPPDATA%\WinRust` and the backup folder. Every tool can run as administrator: read and write state only through it (never `std::fs` by path in the profile), and keep no Notepad session when elevated |
| `regperm_guard.rs` | what the permission editor refuses (rights of SYSTEM / Administrators / TrustedInstaller on machine keys) and the copy of a key's permissions kept before a change |
