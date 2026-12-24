# ADR 0019: The desktop folder watcher

Status: accepted (US-L1-13)

Decision: the desktop window watches the open workspace with `notify` 9 (CC0-1.0), default features off except `macos_fsevent` (FSEvents on macOS, inotify on Linux and recent FreeBSD, kqueue on other BSDs, ReadDirectoryChangesW on Windows). The wasm build does not get it.

1. **Why 9 and not 8.** 8.2 panics inside the FSEvents callback on a flag it does not know and does not report a Windows buffer overflow; 9 does neither. Cost: `xxhash-rust` (BSL-1.0) and a second `windows-sys` version.
2. **Port.** `engine::FolderWatch` hands over what arrived; `engine::Watching` gathers it (300 ms of quiet, 2 s at most) into the parameters of `workspace.rescan`, the only way a page is read again. Lost events and errors give a rescan of everything.
3. **Own writes.** A path where the disk holds what the session already knows is dropped before the rescan, so saving causes no rescan, notice or lost undo step.
4. **Where the adapter lives.** In `ui-egui`, not `store`: on Linux and BSD `notify` needs `mio`, which `cargo xtask layers` keeps out of L1 to L4 (ADR 0005 #9), and only the window watches.
5. **Scope.** The workspace folder (to see `pages/` appear or be replaced) and `pages/` with all below it; symbolic links are not followed; dot files and folders are ignored. If watching cannot start, the status line says so once; the rescan on focus goes on.
