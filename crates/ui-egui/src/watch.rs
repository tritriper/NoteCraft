//! The folder watcher of the desktop window (US-L1-13, ADR 0019): `notify` behind the engine's
//! [`FolderWatch`] port, and the frame's side of it. It watches the workspace folder itself, to
//! see `pages/` appear or be replaced or the folder go away, and `pages/` with all below it but
//! dot folders. A symbolic link is never followed. What it reports leads to `workspace.rescan`, run like any other command.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::app::{NotecraftApp, tr};
use crate::conflicts::RESCAN;
use notecraft_engine::{FolderWatch, Watching};

/// Asks the window for a frame, from the watcher's thread.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Starts watching a workspace folder; an error says why it cannot.
pub type WatcherFactory = Box<dyn FnMut(&Path, Waker) -> Result<Box<dyn FolderWatch>, String>>;

/// The window's watcher.
#[derive(Default)]
pub(crate) struct FolderWatcher {
    factory: Option<WatcherFactory>,
    /// The workspace folder last started on, whether starting worked or not.
    folder: Option<PathBuf>,
    watching: Option<Watching>,
    /// A failure of this folder's watcher has been said.
    said: bool,
    /// A workspace was opened: start again, even on the same folder.
    again: bool,
}

impl FolderWatcher {
    /// The next frame starts a new watcher for the open workspace.
    pub(crate) fn restart(&mut self) {
        self.again = true;
    }

    /// Drops the watcher. The library's drop may panic, which must not take the window down.
    fn stop(&mut self) {
        if let Some(watching) = self.watching.take() {
            let _ = catch_unwind(AssertUnwindSafe(move || drop(watching)));
        }
    }
}

impl Drop for FolderWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

impl NotecraftApp {
    /// Watches the open workspace's folder with watchers made by `factory` (the desktop window
    /// passes [`disk_watcher`]; without one nothing is watched).
    pub fn set_folder_watcher(&mut self, factory: WatcherFactory) {
        self.watcher.stop();
        self.watcher.factory = Some(factory);
        self.watcher.restart();
    }

    /// One frame of the watcher: follows the open workspace, and runs the rescan that is due.
    pub(crate) fn watch_folder(&mut self, ctx: &egui::Context) {
        if self.watcher.factory.is_none() {
            return;
        }
        let open = self.session.workspace_dir().filter(|_| self.workspace.is_some()).map(Path::to_path_buf);
        if std::mem::take(&mut self.watcher.again) || open != self.watcher.folder {
            self.start_watching(ctx, open);
        }
        let Some(watching) = self.watcher.watching.as_mut() else { return };
        // egui's clock: seconds since the window started.
        let now_ms = ctx.input(|i| (i.time * 1000.0) as u64);
        let step = watching.poll(&self.session, now_ms);
        if let Some(params) = step.rescan {
            // What it found, or why it failed, is in the status line.
            let _ = self.run_command(RESCAN, &params);
        }
        if step.stopped {
            self.watcher.stop();
            self.say(format!(
                "{}. {}",
                tr("Watching the folder stopped: it was removed or renamed. Open the workspace again to watch it"),
                tr("Changes are read when the window gets focus back")
            ));
        }
        if let Some(why) = step.failure {
            self.say_not_watched(&why);
        }
        if let Some(ms) = step.wait_ms {
            ctx.request_repaint_after(Duration::from_millis(ms));
        }
    }

    fn start_watching(&mut self, ctx: &egui::Context, open: Option<PathBuf>) {
        self.watcher.stop();
        self.watcher.said = false;
        self.watcher.folder.clone_from(&open);
        let (Some(folder), Some(factory)) = (open, self.watcher.factory.as_mut()) else { return };
        let ctx = ctx.clone();
        let waker: Waker = Arc::new(move || ctx.request_repaint());
        let started = catch_unwind(AssertUnwindSafe(|| factory(&folder, waker))).unwrap_or_else(|_| Err("internal error".to_owned()));
        match started {
            Ok(port) => self.watcher.watching = Some(Watching::new(port)),
            Err(why) => self.say_not_watched(&why),
        }
    }

    /// Said once per workspace, in the status line. The rescan on focus goes on.
    fn say_not_watched(&mut self, why: &str) {
        if std::mem::replace(&mut self.watcher.said, true) {
            return;
        }
        let why: String = why.chars().take(200).collect();
        let message =
            format!("{} ({why}). {}", tr("Changes made outside NoteCraft are not watched"), tr("They are read when the window gets focus back"));
        self.say(message);
    }

    /// Adds `message` to the status line, which is a live region.
    fn say(&mut self, message: String) {
        self.status = if self.status.is_empty() { message } else { format!("{}. {message}", self.status) };
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use disk::disk_watcher;

#[cfg(not(target_arch = "wasm32"))]
mod disk {
    use std::collections::BTreeSet;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::{Component, Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    use notecraft_engine::{FolderWatch, WatchBatch};
    use notify::event::ModifyKind;
    use notify::{Config, ErrorKind, Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};

    use super::Waker;

    const PAGES: &str = "pages";
    /// More paths than this waiting to be taken count as lost events, which bounds the memory.
    const PENDING_MAX: usize = 1_000;
    /// How deep `pages/` is walked, as deep as a rescan goes.
    const DEPTH_MAX: usize = 64;
    /// Where the system takes one watch per folder (inotify), they are set one by one, so that a
    /// dot folder takes none. Elsewhere one recursive watch covers the tree.
    const PER_FOLDER: bool = cfg!(any(target_os = "linux", target_os = "android"));

    #[derive(Default)]
    struct Pending {
        paths: BTreeSet<String>,
        /// Paths that were created, removed or renamed: a folder there has to be watched.
        moved: BTreeSet<String>,
        lost: bool,
        /// Events were lost, or `pages/` was replaced: all of it has to be watched again.
        again: bool,
        /// The workspace folder itself was removed or renamed.
        stopped: bool,
        failure: Option<String>,
    }

    fn locked(pending: &Mutex<Pending>) -> MutexGuard<'_, Pending> {
        pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    struct DiskWatch {
        watcher: RecommendedWatcher,
        pending: Arc<Mutex<Pending>>,
        root: PathBuf,
        /// The folders watched below the workspace folder.
        folders: BTreeSet<PathBuf>,
    }

    /// Watches `dir`, a workspace folder. `waker` is called when something arrives.
    pub fn disk_watcher(dir: &Path, waker: Waker) -> Result<Box<dyn FolderWatch>, String> {
        // The library talks to its own thread; a failure there must not take the window down.
        catch_unwind(AssertUnwindSafe(|| start(dir, waker).map(|w| Box::new(w) as Box<dyn FolderWatch>)))
            .unwrap_or_else(|_| Err("the watcher stopped unexpectedly".to_owned()))
    }

    fn start(dir: &Path, waker: Waker) -> Result<DiskWatch, String> {
        let pending = Arc::new(Mutex::new(Pending::default()));
        let (shared, root) = (pending.clone(), dir.to_path_buf());
        let handler = move |event: notify::Result<Event>| {
            if note(&mut locked(&shared), &root, event) {
                waker();
            }
        };
        // Reading a file, as a rescan does, is not a change: not asked for, it fills no queue.
        let config = Config::default().with_follow_symlinks(false).with_event_kinds(EventKindMask::CORE);
        let mut watcher = RecommendedWatcher::new(handler, config).map_err(|e| e.to_string())?;
        watcher.watch(dir, RecursiveMode::NonRecursive).map_err(|e| e.to_string())?;
        let mut watch = DiskWatch { watcher, pending, root: dir.to_path_buf(), folders: BTreeSet::new() };
        watch.add_tree(&dir.join(PAGES))?;
        Ok(watch)
    }

    /// Takes one event in; whether there is something new to take.
    fn note(pending: &mut Pending, root: &Path, event: notify::Result<Event>) -> bool {
        let event = match event {
            Ok(e) => e,
            Err(e) => {
                (pending.lost, pending.again) = (true, true);
                if matches!(e.kind, ErrorKind::MaxFilesWatch) {
                    pending.failure = Some(e.to_string());
                }
                return true;
            }
        };
        if event.need_rescan() {
            (pending.lost, pending.again) = (true, true);
            return true;
        }
        if matches!(event.kind, EventKind::Access(_)) {
            return false;
        }
        let moved = matches!(event.kind, EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)));
        let gone = moved && !matches!(event.kind, EventKind::Create(_));
        let mut news = false;
        for path in &event.paths {
            if gone && path == root {
                (pending.stopped, news) = (true, true);
                continue;
            }
            let Some(path) = relative(root, path) else { continue };
            if path == PAGES {
                // Some systems report the folder whenever something in it changes.
                if moved {
                    (pending.lost, pending.again, news) = (true, true, true);
                }
            } else if pending.paths.len() < PENDING_MAX && pending.moved.len() < PENDING_MAX {
                if moved && PER_FOLDER {
                    pending.moved.insert(path.clone());
                }
                pending.paths.insert(path);
                news = true;
            } else {
                (pending.lost, pending.again, news) = (true, true, true);
            }
        }
        news
    }

    /// `path` below `root` as a workspace path, if it is `pages` or lies under it and holds no
    /// dot file or dot folder.
    fn relative(root: &Path, path: &Path) -> Option<String> {
        let mut parts = Vec::new();
        for c in path.strip_prefix(root).ok()?.components() {
            let Component::Normal(name) = c else { return None };
            let name = name.to_str()?;
            if name.starts_with('.') {
                return None;
            }
            parts.push(name);
        }
        (parts.first() == Some(&PAGES)).then(|| parts.join("/"))
    }

    /// A folder itself, not a link to one.
    fn is_folder(path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
    }

    impl DiskWatch {
        /// Watches `top` and the folders below it, if it is a folder (Git keeps no empty one).
        fn add_tree(&mut self, top: &Path) -> Result<(), String> {
            let mode = if PER_FOLDER { RecursiveMode::NonRecursive } else { RecursiveMode::Recursive };
            let mut stack = vec![(top.to_path_buf(), 0)];
            while let Some((folder, depth)) = stack.pop() {
                if !is_folder(&folder) {
                    continue;
                }
                if let Err(e) = self.watcher.watch(&folder, mode) {
                    // Gone in the meantime: its removal is an event of its own.
                    if is_folder(&folder) {
                        return Err(e.to_string());
                    }
                    continue;
                }
                self.folders.insert(folder.clone());
                if !PER_FOLDER || depth >= DEPTH_MAX {
                    continue;
                }
                // Listed after the watch is set, so that no new folder falls in between.
                let Ok(entries) = std::fs::read_dir(&folder) else { continue };
                for entry in entries.flatten() {
                    let hidden = entry.file_name().to_string_lossy().starts_with('.');
                    if !hidden && entry.file_type().is_ok_and(|t| t.is_dir()) {
                        stack.push((entry.path(), depth + 1));
                    }
                }
            }
            Ok(())
        }

        /// Ends the watches of `top` and what lies below it.
        fn drop_tree(&mut self, top: &Path) {
            let gone: Vec<PathBuf> = self.folders.iter().filter(|f| f.starts_with(top)).cloned().collect();
            for folder in gone {
                // It fails when the folder is gone, which also ended its watch.
                let _ = self.watcher.unwatch(&folder);
                self.folders.remove(&folder);
            }
        }

        /// Sets the watches right for what was taken.
        fn follow(&mut self, again: bool, moved: &BTreeSet<String>) -> Result<(), String> {
            let tops: Vec<PathBuf> = if again { vec![self.root.join(PAGES)] } else { moved.iter().map(|p| self.root.join(p)).collect() };
            // All ended before any is set: after a rename the old and the new path are one folder.
            for top in &tops {
                self.drop_tree(top);
            }
            tops.iter().try_for_each(|top| self.add_tree(top))
        }
    }

    impl FolderWatch for DiskWatch {
        fn take(&mut self) -> WatchBatch {
            let taken = std::mem::take(&mut *locked(&self.pending));
            let mut batch = WatchBatch { paths: taken.paths.into_iter().collect(), lost: taken.lost, failure: taken.failure, stopped: taken.stopped };
            if !batch.stopped && (taken.again || !taken.moved.is_empty()) {
                let followed = catch_unwind(AssertUnwindSafe(|| self.follow(taken.again, &taken.moved)));
                if let Err(why) = followed.unwrap_or_else(|_| Err("the watcher stopped unexpectedly".to_owned())) {
                    batch.failure = Some(why);
                }
            }
            batch
        }
    }

    #[cfg(test)]
    mod tests {
        use std::sync::mpsc::{Receiver, channel};
        use std::time::{Duration, Instant};

        use notify::event::Flag;

        use super::*;

        /// A folder with `pages/` in it, and the watcher on it.
        struct Watched {
            dir: PathBuf,
            watch: DiskWatch,
            woken: Receiver<()>,
        }

        impl Watched {
            fn new(tag: &str, pages: &[&str]) -> Watched {
                let dir = std::env::temp_dir().join(format!("nc-diskwatch-{}-{tag}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                let dir = dir.join("ws");
                std::fs::create_dir_all(dir.join(PAGES)).unwrap();
                for folder in pages {
                    std::fs::create_dir_all(dir.join(PAGES).join(folder)).unwrap();
                }
                let dir = dir.canonicalize().unwrap();
                let (tx, woken) = channel();
                let watch = start(
                    &dir,
                    Arc::new(move || {
                        let _ = tx.send(());
                    }),
                )
                .unwrap();
                Watched { dir, watch, woken }
            }

            /// Waits for the events to make `done` true, on a slow machine too.
            fn wait(&self, what: &str, done: impl Fn(&Pending) -> bool) {
                let start = Instant::now();
                while !done(&locked(&self.watch.pending)) {
                    assert!(start.elapsed() < Duration::from_secs(60), "{what}");
                    let _ = self.woken.recv_timeout(Duration::from_millis(100));
                }
            }
        }

        impl Drop for Watched {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(self.dir.parent().unwrap());
            }
        }

        #[test]
        fn after_lost_events_the_folders_they_told_of_are_watched() {
            let mut w = Watched::new("overflow", &[]);
            let missed = w.dir.join("pages/missed");
            std::fs::create_dir(&missed).unwrap();
            w.wait("the new folder", |p| p.paths.contains("pages/missed"));
            // As in an overflow: what told of the folder is gone, only the flag arrives.
            *locked(&w.watch.pending) = Pending::default();
            let overflow = Event::new(EventKind::Other).set_flag(Flag::Rescan);
            assert!(note(&mut locked(&w.watch.pending), &w.dir, Ok(overflow)));
            assert!(w.watch.take().lost);
            std::fs::write(missed.join("late.md"), "x").unwrap();
            w.wait("a file in the folder", |p| p.paths.contains("pages/missed/late.md"));
        }

        #[cfg(any(target_os = "linux", target_os = "android"))]
        #[test]
        fn dot_folders_take_no_watch_and_new_folders_do() {
            let mut w = Watched::new("dots", &[".git/objects", "a/b"]);
            std::fs::create_dir_all(w.dir.join("pages/a/c/.hidden")).unwrap();
            w.wait("the new folder", |p| p.moved.contains("pages/a/c"));
            w.watch.take();
            let names: Vec<String> = w.watch.folders.iter().filter_map(|f| relative(&w.dir, f)).collect();
            assert_eq!(names, ["pages", "pages/a", "pages/a/b", "pages/a/c"]);
            assert!(w.watch.folders.iter().all(|f| !f.to_string_lossy().contains("/.git")));
            // A folder renamed is watched under its new name.
            std::fs::rename(w.dir.join("pages/a"), w.dir.join("pages/z")).unwrap();
            w.wait("the rename", |p| p.moved.contains("pages/z"));
            w.watch.take();
            std::fs::write(w.dir.join("pages/z/b/new.md"), "x").unwrap();
            w.wait("a file below the renamed folder", |p| p.paths.contains("pages/z/b/new.md"));
        }

        #[cfg(any(target_os = "linux", target_os = "android"))]
        #[test]
        fn the_workspace_folder_renamed_away_stops_the_watcher() {
            let mut w = Watched::new("gone", &[]);
            std::fs::rename(&w.dir, w.dir.with_file_name("elsewhere")).unwrap();
            w.wait("the rename", |p| p.stopped);
            assert!(w.watch.take().stopped);
        }
    }
}
