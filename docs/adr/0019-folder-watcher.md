# ADR 0019: The desktop folder watcher

Status: accepted (US-L1-13)

Decision: the desktop window watches the open workspace with `notify` 9 (CC0-1.0), default features off except `macos_fsevent` (FSEvents on macOS, inotify on Linux and recent FreeBSD, kqueue on other BSDs, ReadDirectoryChangesW on Windows). The wasm build does not get it.

1. **Why 9 and not 8.** 8.2 panics inside the FSEvents callback on a flag it does not know and does not report a Windows buffer overflow; 9 does neither. Cost: `xxhash-rust` (BSL-1.0) and a second `windows-sys` version.
2. **Port.** `engine::FolderWatch` hands over what arrived; `engine::Watching` gathers it (300 ms of quiet, 2 s at most) into the parameters of `workspace.rescan`, the only way a page is read again. Lost events and errors give a rescan of everything.
3. **Own writes.** A path where the disk holds what the session already knows is dropped before the rescan, so saving causes no rescan, notice or lost undo step.
4. **Where the adapter lives.** In `ui-egui`, not `store`: on Linux and BSD `notify` needs `mio`, which `cargo xtask layers` keeps out of L1 to L4 (ADR 0005 #9), and only the window watches.
5. **Scope.** The workspace folder (to see `pages/` appear or be replaced, and the folder itself go away) and `pages/` with all below it. Symbolic links are not followed, dot files are ignored. On Linux and Android each folder has its own watch, so that dot folders take none; new, moved and removed folders are followed as their events arrive. Elsewhere one recursive watch covers `pages/` (FSEvents and Windows use one handle whatever the tree holds; on the BSDs a dot folder is watched and its events ignored).
6. **Lost events** (an overflow, a watcher error) set the watches of `pages/` again before the full rescan, since the events may have told of new folders.
7. **Start and stop.** Watching starts with one full rescan, for what was written since the open. If it cannot start, or the workspace folder is removed or renamed, the status line says so; opening the workspace starts it again. The rescan on focus goes on.
