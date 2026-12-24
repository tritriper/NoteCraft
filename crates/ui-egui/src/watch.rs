//! The folder watcher of the desktop window (US-L1-13, ADR 0019): `notify` behind the engine's
//! [`FolderWatch`] port, and the frame's side of it. It watches the workspace folder itself, to
//! see `pages/` appear or be replaced, and `pages/` with all below it. A symbolic link is never
//! followed. What it reports leads to `workspace.rescan`, run like any other command.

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
}

impl NotecraftApp {
    /// Watches the open workspace's folder with watchers made by `factory` (the desktop window
    /// passes [`disk_watcher`]; without one nothing is watched).
    pub fn set_folder_watcher(&mut self, factory: WatcherFactory) {
        self.watcher = FolderWatcher { factory: Some(factory), ..FolderWatcher::default() };
    }

    /// One frame of the watcher: follows the open workspace, and runs the rescan that is due.
    pub(crate) fn watch_folder(&mut self, ctx: &egui::Context) {
        if self.watcher.factory.is_none() {
            return;
        }
        let open = self.session.workspace_dir().filter(|_| self.workspace.is_some()).map(Path::to_path_buf);
        if open != self.watcher.folder {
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
        if let Some(why) = step.failure {
            self.say_not_watched(&why);
        }
        if let Some(ms) = step.wait_ms {
            ctx.request_repaint_after(Duration::from_millis(ms));
        }
    }

    fn start_watching(&mut self, ctx: &egui::Context, open: Option<PathBuf>) {
        self.watcher.watching = None;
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
    use notify::{Config, ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

    use super::Waker;

    const PAGES: &str = "pages";
    /// More paths than this waiting to be taken count as lost events, which bounds the memory.
    const PENDING_MAX: usize = 1_000;

    #[derive(Default)]
    struct Pending {
        paths: BTreeSet<String>,
        lost: bool,
        /// `pages/` itself was created, removed or renamed: it has to be watched again.
        replaced: bool,
        failure: Option<String>,
    }

    fn locked(pending: &Mutex<Pending>) -> MutexGuard<'_, Pending> {
        pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    struct DiskWatch {
        watcher: RecommendedWatcher,
        pending: Arc<Mutex<Pending>>,
        pages: PathBuf,
        watched: bool,
    }

    /// Watches `dir`, a workspace folder. `waker` is called when something arrives.
    pub fn disk_watcher(dir: &Path, waker: Waker) -> Result<Box<dyn FolderWatch>, String> {
        // The library talks to its own thread; a failure there must not take the window down.
        catch_unwind(AssertUnwindSafe(|| start(dir, waker))).unwrap_or_else(|_| Err("the watcher stopped unexpectedly".to_owned()))
    }

    fn start(dir: &Path, waker: Waker) -> Result<Box<dyn FolderWatch>, String> {
        let pending = Arc::new(Mutex::new(Pending::default()));
        let (shared, root) = (pending.clone(), dir.to_path_buf());
        let handler = move |event: notify::Result<Event>| {
            if note(&mut locked(&shared), &root, event) {
                waker();
            }
        };
        let mut watcher = RecommendedWatcher::new(handler, Config::default().with_follow_symlinks(false)).map_err(|e| e.to_string())?;
        watcher.watch(dir, RecursiveMode::NonRecursive).map_err(|e| e.to_string())?;
        let mut watch = DiskWatch { watcher, pending, pages: dir.join(PAGES), watched: false };
        watch.watch_pages()?;
        Ok(Box::new(watch))
    }

    /// Takes one event in; whether there is something new to take.
    fn note(pending: &mut Pending, root: &Path, event: notify::Result<Event>) -> bool {
        let event = match event {
            Ok(e) => e,
            Err(e) => {
                pending.lost = true;
                if matches!(e.kind, ErrorKind::MaxFilesWatch) {
                    pending.failure = Some(e.to_string());
                }
                return true;
            }
        };
        if event.need_rescan() {
            pending.lost = true;
            return true;
        }
        // Reading a file, as a rescan does, is not a change.
        if matches!(event.kind, EventKind::Access(_)) {
            return false;
        }
        let moved = matches!(event.kind, EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)));
        let mut news = false;
        for path in &event.paths {
            let Some(path) = relative(root, path) else { continue };
            if path == PAGES {
                // Some systems report the folder whenever something in it changes.
                if moved {
                    (pending.replaced, news) = (true, true);
                }
            } else if pending.paths.len() < PENDING_MAX {
                pending.paths.insert(path);
                news = true;
            } else {
                (pending.lost, news) = (true, true);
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

    impl DiskWatch {
        /// Watches `pages/` if it is a folder (Git keeps no empty one). A link is not followed.
        fn watch_pages(&mut self) -> Result<(), String> {
            if std::mem::take(&mut self.watched) {
                // It fails when the watched folder is gone, which also ended the watch.
                let _ = self.watcher.unwatch(&self.pages);
            }
            if std::fs::symlink_metadata(&self.pages).is_ok_and(|m| m.is_dir()) {
                self.watcher.watch(&self.pages, RecursiveMode::Recursive).map_err(|e| e.to_string())?;
                self.watched = true;
            }
            Ok(())
        }
    }

    impl FolderWatch for DiskWatch {
        fn take(&mut self) -> WatchBatch {
            let taken = std::mem::take(&mut *locked(&self.pending));
            let mut batch = WatchBatch { paths: taken.paths.into_iter().collect(), lost: taken.lost, failure: taken.failure };
            if taken.replaced {
                batch.lost = true;
                let again = catch_unwind(AssertUnwindSafe(|| self.watch_pages()));
                if let Some(why) = again.unwrap_or_else(|_| Err("the watcher stopped unexpectedly".to_owned())).err() {
                    batch.failure = Some(why);
                }
            }
            batch
        }
    }
}
