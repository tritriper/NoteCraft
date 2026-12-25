//! The desktop folder watcher (US-L1-13, SPEC §5.1.12): its port, and the gathering of what it
//! reports into `workspace.rescan` calls. Nothing here reloads a page: the caller runs the
//! command. The adapter over the file system lives with the window (ADR 0019).

use std::collections::BTreeSet;

use notecraft_store::RelPath;
use serde_json::{Value, json};

use crate::pages::ROOT;
use crate::pages::{strip_md, unnameable};
use crate::session::Session;

/// How long the folder has to be quiet before what changed is read.
pub const QUIET_MS: u64 = 300;
/// The longest a change waits while others keep arriving.
pub const MAX_WAIT_MS: u64 = 2_000;
/// More paths than this in one gathering are a full rescan.
const PATHS_MAX: usize = 500;

/// What a watcher reports since it was last asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchBatch {
    /// Workspace-relative, `/`-separated paths under `pages/` that something happened to.
    pub paths: Vec<String>,
    /// Events were lost (an overflow, an error): anything may have changed.
    pub lost: bool,
    /// Why the folder is no longer watched completely, when it is not.
    pub failure: Option<String>,
    /// The workspace folder itself was removed or renamed: nothing more will arrive.
    pub stopped: bool,
}

/// A watcher of one workspace folder.
pub trait FolderWatch {
    /// What arrived since the last call, without waiting.
    fn take(&mut self) -> WatchBatch;
}

/// What the caller does now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WatchStep {
    /// Parameters to run `workspace.rescan` with.
    pub rescan: Option<Value>,
    /// Ask again after this long, even if nothing arrives.
    pub wait_ms: Option<u64>,
    /// To be told to the person.
    pub failure: Option<String>,
    /// The watcher is of no more use: drop it and tell the person.
    pub stopped: bool,
}

/// A watcher and what it reported and is not yet due.
pub struct Watching {
    port: Box<dyn FolderWatch>,
    paths: BTreeSet<String>,
    lost: bool,
    /// When the first and the last of the gathered events were taken.
    since: Option<(u64, u64)>,
    /// Not asked yet.
    fresh: bool,
}

impl Watching {
    /// Starts with one full rescan due: what was written between the scan of the open and the
    /// start of the watcher reported no event.
    pub fn new(port: Box<dyn FolderWatch>) -> Watching {
        Watching { port, paths: BTreeSet::new(), lost: false, since: None, fresh: true }
    }

    /// Takes what arrived and, once the folder is quiet or the changes have waited long enough,
    /// says which rescan is due. Paths where `session` finds what it already knows (its own
    /// writes) are left out, so that they cause nothing.
    pub fn poll(&mut self, session: &Session, now_ms: u64) -> WatchStep {
        let batch = self.port.take();
        if batch.stopped {
            self.since = None;
            return WatchStep { stopped: true, ..WatchStep::default() };
        }
        let lost = batch.lost || std::mem::take(&mut self.fresh);
        let mut arrived = lost;
        self.lost |= lost;
        for path in batch.paths {
            if path == ROOT {
                (self.lost, arrived) = (true, true);
            } else if unopened(&path) {
                // The scopes of a rescan cannot name it: the whole tree is looked at.
                (self.lost, arrived) = (true, true);
            } else if watched(&path) {
                arrived = true;
                if self.paths.len() < PATHS_MAX {
                    self.paths.insert(path);
                } else if !self.paths.contains(&path) {
                    self.lost = true;
                }
            }
        }
        if arrived {
            let first = self.since.map_or(now_ms, |(first, _)| first);
            self.since = Some((first, now_ms));
        }
        let mut step = WatchStep { failure: batch.failure, ..WatchStep::default() };
        let Some((first, last)) = self.since else { return step };
        let due = last.saturating_add(QUIET_MS).min(first.saturating_add(MAX_WAIT_MS));
        if now_ms < due {
            step.wait_ms = Some(due - now_ms);
            return step;
        }
        self.since = None;
        let paths = std::mem::take(&mut self.paths);
        if std::mem::take(&mut self.lost) {
            step.rescan = Some(json!({}));
        } else {
            let differs = session.rescan_scopes(paths);
            if !differs.is_empty() {
                step.rescan = Some(json!({ "paths": differs }));
            }
        }
        step
    }
}

/// A path `workspace.rescan` accepts, under `pages/`, with no dot file or dot folder in it.
/// A Markdown file of the page tree that is not opened because of its name. No file has a NUL.
fn unopened(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some(ROOT) && parts.all(|p| !p.starts_with('.')) && !path.contains('\0') && strip_md(path).is_some() && unnameable(path)
}

fn watched(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some(ROOT) && parts.all(|p| !p.starts_with('.')) && RelPath::parse(path).is_ok()
}
