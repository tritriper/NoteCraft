//! The editing session: `run` is the one entry point for every command.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use notecraft_model::{Clock, GenError, Id, IdGen, SystemClock};
use notecraft_store::{Actor, LockError, ReadOnlyReason, WriteLock, digest, is_reserved};
use serde_json::{Map, Value, json};

use crate::blocks::{Armed, BlockTable, Coalesce, EditState, Selection, Typing};
use crate::commands::PAGE_FILE_MAX;
use crate::commands::page::rev_of;
use crate::conflicts;
use crate::ctx::{Ctx, Staged, no_workspace};
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::feed::{ChangeRecord, Feed, FileChange};
use crate::files::{DiskFiles, Files};
use crate::history::{Change, History, HistoryEntry, Step};
use crate::journal::{Planned, Tx, recover};
use crate::lock::{LOCK_WAIT, Process, lock_error, me};
use crate::pages::case_folded;
use crate::registry::{Handler, Registry};
use crate::rescan::{self, Noticed, Seen, Snapshot};
use crate::roots::{Roots, outside};
use crate::search::{IndexStatus, SearchCache};
use crate::workspace::{self, Opened};

/// A change found outside a rescan, until a rescan reports it.
struct Due {
    /// Whether the file existed as it was last reported.
    existed: bool,
    /// The undo history it cost, told again to whoever rescans.
    notices: Vec<Value>,
}

/// What a watcher's path holds, compared with what the session knows.
enum OnDisk {
    Known,
    Changed,
    /// The parent folder has to be looked at.
    Parent,
}

/// The names in the folders listed while looking at a watcher's paths.
type Listings = HashMap<String, HashSet<String>>;

/// Whether the folder of `path` lists it under exactly this name.
fn listed(files: &dyn Files, path: &str, listings: &mut Listings) -> bool {
    let Some((parent, name)) = path.rsplit_once('/') else { return true };
    listings.entry(parent.to_string()).or_insert_with(|| files.list(parent).unwrap_or_default().into_iter().map(|e| e.name).collect()).contains(name)
}

/// The most undo notices one rescan reports.
const NOTICES_MAX: usize = 200;

/// A registry, the workspace files (optional), the open workspace, the automation roots, the id
/// generator and the undo history.
pub struct Session {
    registry: Registry,
    files: Option<Box<dyn Files>>,
    history: History,
    ids: RefCell<IdGen>,
    workspace: Option<notecraft_store::Workspace>,
    roots: Option<Roots>,
    /// Whether the open workspace lies inside the write root (always true without roots).
    writable: bool,
    /// A compensation or a journal removal left something: the next command recovers first
    /// (ADR 0008 #13).
    recovery_pending: bool,
    /// A recovery left targets alone: the session refuses changes until it is reopened
    /// (ADR 0008 #12).
    recovery_blocked: bool,
    /// What this session last read or wrote, by path: the digest of the bytes, `None` for an
    /// absent file. The hash check of a commit compares it with the file under the lock
    /// (ADR 0008 #4).
    seen: RefCell<HashMap<String, Option<String>>>,
    /// The page files as the session last knew them (at open, after its own writes, at a rescan):
    /// what `workspace.rescan` compares the disk with.
    snapshot: Snapshot,
    /// The changes to items, from commands and from outside (SPEC 5.0.7).
    feed: Feed,
    /// What was found changed outside and no rescan has reported yet. What the session knows of
    /// the files (`snapshot`, `seen`) moves on as soon as they are read; this does not.
    due: BTreeMap<String, Due>,
    /// Whether the last open could look at the whole page tree.
    scanned: bool,
    /// The files not opened because of their names that have been said already.
    skipped: RefCell<BTreeSet<String>>,
    /// Page files read by the last walk of the tree.
    page_reads: Cell<usize>,
    /// Notices of undo steps dropped by the running command, for its result.
    dropped: Vec<Value>,
    /// How long a mutating command waits for another writer (ADR 0007 #8).
    lock_wait: Duration,
    /// Which kind of process this is, for the lock record (ADR 0008 #9).
    process: Process,
    /// While a batch runs: what its commands staged so far, for the later ones to read (`batch`).
    pending: Option<Pending>,
    /// Block ids per page version, the selection and the typing step (US-L1-03; never on disk).
    block_ids: RefCell<BlockTable>,
    edit: RefCell<EditState>,
    clock: RefCell<Box<dyn Clock + Send>>,
    /// The full-text index, built or being built (`search`).
    search: RefCell<SearchCache>,
    /// Whether opening a workspace starts to build its index.
    background_index: bool,
}

impl Session {
    /// A session without files: commands that must write are `disabled` (`no_workspace`).
    pub fn new(registry: Registry) -> Session {
        Session {
            registry,
            files: None,
            history: History::default(),
            ids: RefCell::new(IdGen::new()),
            workspace: None,
            roots: None,
            writable: true,
            recovery_pending: false,
            recovery_blocked: false,
            seen: RefCell::new(HashMap::new()),
            snapshot: Snapshot::default(),
            feed: Feed::default(),
            due: BTreeMap::new(),
            scanned: false,
            skipped: RefCell::default(),
            page_reads: Cell::new(0),
            dropped: Vec::new(),
            lock_wait: LOCK_WAIT,
            process: Process::default(),
            pending: None,
            block_ids: RefCell::new(BlockTable::default()),
            edit: RefCell::new(EditState::default()),
            clock: RefCell::new(Box::new(SystemClock)),
            search: RefCell::new(SearchCache::default()),
            background_index: false,
        }
    }

    /// Replaces the clock that times typing steps (tests move it by hand).
    pub fn set_clock(&mut self, clock: Box<dyn Clock + Send>) {
        self.clock = RefCell::new(clock);
    }

    pub(crate) fn clock_ms(&self) -> u64 {
        self.clock.borrow_mut().now_ms().unwrap_or(0)
    }

    pub(crate) fn block_ids(&self) -> &RefCell<BlockTable> {
        &self.block_ids
    }

    pub(crate) fn edit_state(&self) -> &RefCell<EditState> {
        &self.edit
    }

    pub(crate) fn search_cache(&self) -> &RefCell<SearchCache> {
        &self.search
    }

    /// From now on, and at once for an open workspace, the full-text index is built on a thread
    /// of its own when a workspace opens, without waiting for a search (SPEC §8; the app).
    pub fn index_in_background(&mut self) {
        self.background_index = true;
        self.start_index();
    }

    fn start_index(&mut self) {
        if let (true, Some(ws)) = (self.background_index, &self.workspace) {
            self.search.get_mut().start(ws);
        }
    }

    pub fn index_status(&self) -> IndexStatus {
        self.search.borrow().status()
    }

    /// Takes in the background build if it has ended, without waiting; whether it just did.
    pub fn poll_index(&mut self) -> bool {
        self.search.get_mut().finish(false)
    }

    /// Marks page files (workspace-relative) changed outside the session, so that the next search
    /// reads them again. Like `workspace.rescan`, but for paths the caller knows: it reads and
    /// writes nothing itself, and ignores a path that cannot be a page.
    pub fn mark_search_stale(&mut self, paths: &[&str]) {
        for path in paths {
            self.search.get_mut().touch(path);
        }
    }

    /// Undoes the newest step and forgets it, so that redo cannot bring back what was refused:
    /// for a caller that made a change, read it back and does not keep it.
    pub fn take_back(&mut self, actor: &Actor) -> Result<(), CmdError> {
        self.run("edit.undo", &Value::Object(Map::new()), actor)?;
        self.history.redo.pop_back();
        Ok(())
    }

    /// Drops the armed marks: for a window whose caret left the text without a command.
    pub fn disarm(&mut self) {
        self.edit.borrow_mut().armed = None;
    }

    /// The marks armed for the text typed next, by the names `text.toggleMark` takes, each with
    /// whether that text gets it or is to be without it. Empty without a mark `actor` armed.
    pub fn armed_marks(&self, actor: &Actor) -> Vec<(&'static str, bool)> {
        let edit = self.edit.borrow();
        let here = |a: &&Armed| edit.selection.is_some_and(|s| s.page == a.page && s.block == a.block && s.from == a.at && s.to == a.at);
        edit.armed.as_ref().filter(|a| a.actor == *actor).filter(here).map_or_else(Vec::new, |a| a.marks.clone())
    }

    /// Drops the armed marks when `command`, about to run, is one that drops them.
    fn drop_armed(&self, command: &str, mutates: bool) {
        if mutates && !matches!(command, "text.toggleMark" | "text.insert") {
            self.edit.borrow_mut().armed = None;
        }
    }

    pub fn selection(&self) -> Option<Selection> {
        self.edit.borrow().selection
    }

    pub(crate) fn undo_len(&self) -> usize {
        self.history.undo.len()
    }

    pub fn with_files(registry: Registry, files: Box<dyn Files>) -> Session {
        Session { files: Some(files), ..Session::new(registry) }
    }

    /// Confines `workspace.create` and `workspace.open` (CLI and MCP; `None` removes the limit).
    pub fn set_roots(&mut self, roots: Option<Roots>) {
        self.roots = roots;
    }

    /// How long a mutating command or a read-write open waits for another writer.
    pub fn set_lock_wait(&mut self, wait: Duration) {
        self.lock_wait = wait;
    }

    /// Names this process in the lock record: `App` (the default), `Cli` or `Mcp`.
    pub fn set_process(&mut self, process: Process) {
        self.process = process;
    }

    pub(crate) fn process(&self) -> Process {
        self.process
    }

    /// Makes the open workspace read-only for `reason`, files included (a lock the file system
    /// cannot give, ADR 0008 #10). The history stays.
    fn go_read_only(&mut self, reason: ReadOnlyReason) {
        if let Some(ws) = self.workspace.take() {
            let ws = ws.with_read_only(reason);
            self.files = Some(Box::new(DiskFiles(ws.clone())));
            self.workspace = Some(ws);
        }
    }

    /// Whether a workspace was opened or created (not set by `with_files`).
    pub fn is_open(&self) -> bool {
        self.workspace.is_some()
    }

    /// The folder of the open workspace.
    pub fn workspace_dir(&self) -> Option<&std::path::Path> {
        self.workspace.as_ref().map(|w| w.dir())
    }

    /// The size of the workspace file at `path` and a text that changes when the file does; `None`
    /// when no such file is there. For an app that shows an image or a file of a page.
    pub fn file_state(&self, path: &str) -> Result<Option<(u64, String)>, CmdError> {
        let Some(files) = self.files() else { return Ok(None) };
        let Some(size) = files.size(path)? else { return Ok(None) };
        Ok(Some((size, files.stamp(path)?.unwrap_or_default())))
    }

    /// The bytes of the workspace file at `path`, unless it is over `max` bytes or not there.
    pub fn file_bytes(&self, path: &str, max: u64) -> Result<Option<Vec<u8>>, CmdError> {
        match self.file_state(path)? {
            Some((size, _)) if size <= max => Ok(self.files().map(|f| f.read(path)).transpose()?.flatten()),
            _ => Ok(None),
        }
    }

    /// Drops the undo and redo steps: what was done so far is how the workspace starts.
    pub(crate) fn forget_steps(&mut self) {
        self.history = History::default();
    }

    /// What `workspace.rescan` has to look at for `paths` (page files or folders under `pages/`)
    /// that something happened to: nothing where the disk holds what the session last knew, as
    /// after its own writes; else the path, or its parent folder when a rescan of the path alone
    /// would miss something. Reads only.
    pub(crate) fn rescan_scopes(&self, paths: impl IntoIterator<Item = String>) -> BTreeSet<String> {
        let Some(files) = self.files.as_deref() else { return BTreeSet::new() };
        let mut listings = Listings::new();
        paths
            .into_iter()
            .filter_map(|path| match catch_unwind(AssertUnwindSafe(|| self.on_disk(files, &path, &mut listings))).unwrap_or(OnDisk::Changed) {
                OnDisk::Known => None,
                OnDisk::Changed => Some(path),
                OnDisk::Parent => path.rsplit_once('/').map(|(parent, _)| parent.to_string()),
            })
            .collect()
    }

    fn on_disk(&self, files: &dyn Files, path: &str, listings: &mut Listings) -> OnDisk {
        let below = format!("{path}/");
        let known_below = || self.snapshot.range(below.clone()..).take_while(|(p, _)| p.starts_with(&below));
        let has_below = known_below().next().is_some();
        let same = if rescan::is_page_path(path) {
            match (self.snapshot.get(path), files.read(path)) {
                (Some(known), Ok(Some(bytes))) => known.rev == Some(rev_of(&bytes)),
                // Gone, but it was a folder of pages whose name ends like a page file.
                (None, Ok(None)) if has_below => return OnDisk::Parent,
                (None, Ok(None)) => return OnDisk::Known,
                _ => false,
            }
        } else {
            let id = self.workspace_id();
            let Ok((now, _)) = rescan::walk_below(files, id.as_deref(), &self.snapshot, self.clock_ms(), path) else { return OnDisk::Changed };
            known_below().count() == now.len() && now.iter().all(|(p, f)| self.snapshot.get(p).is_some_and(|k| k.same(f)))
        };
        if !same {
            return OnDisk::Changed;
        }
        // Where the file system ignores case, the old spelling of a renamed file or folder still
        // reads; its folder's listing tells the two apart.
        if (has_below || self.snapshot.contains_key(path)) && !listed(files, path, listings) {
            return OnDisk::Parent;
        }
        OnDisk::Known
    }

    /// Whether the open workspace refuses changes.
    pub fn read_only(&self) -> bool {
        self.recovery_blocked || self.workspace.as_ref().is_some_and(|w| w.read_only().is_some())
    }

    /// Remembers what a read found at `path` (ADR 0008 #4).
    pub(crate) fn note_seen(&self, path: &str, bytes: Option<&[u8]>) {
        self.seen.borrow_mut().insert(path.to_string(), bytes.map(digest));
    }

    pub(crate) fn workspace(&self) -> Option<&notecraft_store::Workspace> {
        self.workspace.as_ref()
    }

    pub(crate) fn roots(&self) -> Option<&Roots> {
        self.roots.as_ref()
    }

    /// The next id from the session's generator (ids increase within one session).
    pub(crate) fn next_id(&self) -> Result<Id, GenError> {
        self.ids.borrow_mut().generate()
    }

    /// Whether the session can read files (an open workspace, or a port given to `with_files`).
    pub(crate) fn has_files(&self) -> bool {
        self.files.is_some()
    }

    /// What a running batch has staged so far, per path (`true`: written, `false`: removed).
    pub(crate) fn pending_changes(&self) -> Vec<(String, bool)> {
        match &self.pending {
            Some(p) => p.order.iter().filter_map(|path| p.latest.get(path).map(|v| (path.clone(), v.is_some()))).collect(),
            None => Vec::new(),
        }
    }

    /// Swaps in the new workspace state with one assignment each, and clears the history.
    pub(crate) fn install(&mut self, opened: Option<Opened>) {
        let previous = self.workspace.as_ref().map(|w| w.dir().to_path_buf());
        match opened {
            Some(o) => {
                self.files = Some(Box::new(DiskFiles(o.workspace.clone())));
                self.workspace = Some(o.workspace);
                self.writable = o.writable;
            }
            None => {
                self.files = None;
                self.workspace = None;
                self.writable = true;
            }
        }
        self.history = History::default();
        *self.edit.borrow_mut() = EditState::default();
        self.recovery_pending = false;
        self.recovery_blocked = false;
        self.seen.borrow_mut().clear();
        // Reopening the workspace keeps what is known of the files that did not change. A tree
        // too large to read leaves an empty snapshot; the rescan then reports the limit.
        let dir = self.workspace.as_ref().map(|w| w.dir().to_path_buf());
        let known = std::mem::take(&mut self.snapshot);
        if dir.is_some() && dir == previous {
            self.snapshot = known;
        }
        let view = self.files.is_some().then(|| self.current_view().ok()).flatten();
        self.scanned = view.is_some();
        self.snapshot = view.unwrap_or_default();
        self.dropped.clear();
        self.due.clear();
        self.feed.clear();
        *self.search.borrow_mut() = SearchCache::default();
        self.start_index();
    }

    fn workspace_id(&self) -> Option<String> {
        self.workspace.as_ref().map(|w| w.manifest().id_text.clone())
    }

    /// How many page files the last rescan, undo, open or conflict list read.
    #[doc(hidden)]
    pub fn page_reads(&self) -> usize {
        self.page_reads.get()
    }

    /// A count that grows with every change made outside that the session notices, however it
    /// notices it: a window reads the files again when it moved.
    pub fn external_changes(&self) -> u64 {
        self.feed.external()
    }

    /// Keeps `path` due for the next rescan; `before` is how it was last reported.
    fn keep_due(&mut self, path: &str, before: Option<&Seen>, notices: &[Value]) {
        let due = self.due.entry(path.to_string()).or_insert_with(|| Due { existed: before.is_some(), notices: Vec::new() });
        // Changed twice before a rescan, it is said once.
        for n in notices.iter().filter(|n| n.get("path").and_then(Value::as_str) == Some(path)) {
            if !due.notices.contains(n) {
                due.notices.push(n.clone());
            }
        }
    }

    /// The change feed, oldest first (SPEC 5.0.7).
    pub fn changes(&self) -> Vec<ChangeRecord> {
        self.feed.records()
    }

    /// What a command's read of `path` says that the session did not know: the file was changed,
    /// added or removed outside.
    pub(crate) fn changed_outside(&self, path: &str, bytes: Option<&[u8]>) -> Option<Noticed> {
        if self.workspace.is_none() || !rescan::is_page_path(path) {
            return None;
        }
        let rev = bytes.map(rev_of);
        let changed = match self.snapshot.get(path) {
            Some(known) => known.rev != rev,
            None => rev.is_some() && self.scanned,
        };
        changed.then(|| {
            let id = self.workspace_id();
            let now = bytes.map(|b| Seen::of(None, path, Some(b), id.as_deref(), 0));
            (path.to_string(), now)
        })
    }

    /// An item read again from disk after an external change: it is recorded, and the undo steps
    /// that touch it are dropped, with a notice (SPEC 5.0.2).
    fn reloaded(&mut self, noticed: Vec<Noticed>) {
        let mut external = Vec::new();
        let mut paths = HashSet::new();
        for (path, now) in noticed {
            if !paths.insert(path.clone()) {
                continue;
            }
            external.push((path.clone(), self.snapshot.get(&path).cloned(), now.clone()));
            self.search.get_mut().touch(&path);
            rescan::note_written(&mut self.snapshot, &path, now);
        }
        if external.is_empty() {
            return;
        }
        let dropped = self.history.drop_touching(&paths);
        let notices = self.undo_notices(&dropped, &self.snapshot);
        for (path, before, _) in &external {
            self.keep_due(path, before.as_ref(), &notices);
        }
        self.dropped.extend(notices);
        let created = external.iter().any(|(_, before, after)| before.is_none() && after.is_some());
        let doubled = if created { rescan::duplicated(&self.snapshot) } else { HashSet::new() };
        let at_ms = self.clock_ms();
        self.feed.record(external, None, at_ms, &doubled);
    }

    /// The page files as they are now; only those that changed since the session last saw them
    /// are read.
    pub(crate) fn current_view(&self) -> Result<Snapshot, CmdError> {
        let files = self.files.as_deref().ok_or_else(no_workspace)?;
        let id = self.workspace_id();
        let now = self.clock_ms();
        let (view, reads) =
            catch_unwind(AssertUnwindSafe(|| rescan::walk(files, id.as_deref(), &self.snapshot, now))).map_err(|_| CmdError::internal())??;
        self.page_reads.set(reads);
        Ok(view)
    }

    /// The conflicted files and the notices of a workspace just opened.
    pub(crate) fn found_at_open(&self) -> (Vec<String>, Vec<Value>) {
        let notices = if self.scanned {
            let skipped = self.files.as_deref().map(rescan::unopenable).unwrap_or_default();
            *self.skipped.borrow_mut() = skipped.iter().cloned().collect();
            let named = skipped.iter().map(|p| (p.as_str(), rescan::BAD_NAME));
            workspace::notices_of(Ok(rescan::unreadable(&self.snapshot).chain(named)))
        } else {
            workspace::notices_of(Err::<std::iter::Empty<_>, _>(CmdError::internal()))
        };
        (rescan::conflicted(&self.snapshot).into_iter().collect(), notices)
    }

    /// `workspace.rescan` (commands.md §2): compares the page files with what the session knew,
    /// reloads what differs and drops the undo steps that touch it. Writes nothing.
    fn rescan(&mut self, params: &Map<String, Value>) -> CmdResult {
        let scope = rescan::Scope::parse(params)?;
        let workspace_id = self.workspace.as_ref().map(|w| w.manifest().id_text.clone()).ok_or_else(no_workspace)?;
        let files = self.files.as_deref().ok_or_else(no_workspace)?;
        let now = self.clock_ms();
        let (mut found, reads) =
            catch_unwind(AssertUnwindSafe(|| rescan::run(files, &workspace_id, &self.snapshot, &scope, now))).map_err(|_| CmdError::internal())??;
        self.page_reads.set(reads);
        // A file that appeared with a name that is not opened is said once.
        let unopened: BTreeSet<String> = rescan::unopenable(files).into_iter().collect();
        let new: Vec<&String> = unopened.iter().filter(|p| scope.holds(p) && !self.skipped.borrow().contains(*p)).collect();
        found.notices.extend(workspace::notices_of(Ok(new.iter().map(|p| (p.as_str(), rescan::BAD_NAME)))));
        {
            let mut said = self.skipped.borrow_mut();
            said.retain(|p| !scope.holds(p));
            said.extend(unopened.iter().filter(|p| scope.holds(p)).cloned());
        }
        let reloaded: HashSet<String> = found.reloaded().cloned().collect();
        let external: Vec<FileChange> = found.reloaded().map(|p| (p.clone(), self.snapshot.get(p).cloned(), found.now.get(p).cloned())).collect();
        let was = rescan::duplicated(&self.snapshot);
        let doubled: HashSet<String> = rescan::duplicated(&found.now).difference(&was).cloned().collect();
        if !reloaded.is_empty() {
            let dropped = self.history.drop_touching(&reloaded);
            let notices = self.undo_notices(&dropped, &found.now);
            found.notices.extend(notices);
            self.edit.borrow_mut().armed = None;
            self.edit.borrow_mut().coalesce = None;
            self.seen.borrow_mut().retain(|path, _| !reloaded.contains(path));
        }
        self.feed.record(external, None, now, &doubled);
        // What a command read or wrote since is reported now, once.
        let due: Vec<String> = self.due.keys().filter(|p| scope.holds(p)).cloned().collect();
        for path in due {
            if let Some(due) = self.due.remove(&path) {
                found.report(&path, due.existed);
                found.notices.extend(due.notices);
            }
        }
        for path in &reloaded {
            self.search.get_mut().touch(path);
            if !found.now.contains_key(path) {
                self.snapshot.remove(path);
            }
        }
        // What was read again and found unchanged need not be read the next time.
        for (path, file) in found.now.iter().filter(|(p, _)| scope.holds(p)) {
            self.snapshot.insert(path.clone(), file.clone());
        }
        Ok(found.to_json())
    }

    /// What the person is told of the undo steps dropped for `paths`.
    fn undo_notices(&self, paths: &BTreeSet<String>, now: &Snapshot) -> Vec<Value> {
        let mut out: Vec<Value> = paths
            .iter()
            .take(NOTICES_MAX)
            .map(|path| {
                let file = now.get(path).or_else(|| self.snapshot.get(path));
                let name = file.and_then(|f| f.title.as_deref()).filter(|t| !t.is_empty()).unwrap_or(path);
                let message = format!("Undo history for {name} was cleared because the file changed outside NoteCraft");
                json!({ "code": "undo_history_cleared", "message": message, "path": path })
            })
            .collect();
        if paths.len() > NOTICES_MAX {
            let count = paths.len() - NOTICES_MAX;
            out.push(json!({ "code": "notices_truncated", "message": "Undo history was cleared for more files than are listed", "count": count }));
        }
        out
    }

    /// The gate for commands that change files: read-only first, then the write root.
    fn write_gate(&self) -> Result<(), CmdError> {
        if self.recovery_blocked {
            return Err(recovery_blocked(&[]));
        }
        let Some(ws) = &self.workspace else { return Ok(()) };
        if let Some(reason) = ws.read_only() {
            let label = match reason {
                ReadOnlyReason::Requested => "opened read-only",
                ReadOnlyReason::NewerFormat => "newer format",
                ReadOnlyReason::Recovery => "recovery needed",
                ReadOnlyReason::NoLock => "no file locks",
            };
            return Err(CmdError::new(ErrorCode::ReadOnly, format!("the workspace is read-only ({label})")).with_detail("reason", reason.as_str()));
        }
        if !self.writable {
            return Err(outside(ws.dir()));
        }
        Ok(())
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The undo steps, oldest first: the command of each and who made it. Read-only; undo and redo
    /// by another actor leave a step's actor alone (SPEC 5.0.2, ADR 0017).
    pub fn history(&self) -> Vec<HistoryEntry> {
        self.history.undo.iter().map(|s| HistoryEntry { command: s.command.clone(), actor: s.actor.clone() }).collect()
    }

    pub fn can_undo(&self) -> bool {
        !self.history.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    pub(crate) fn files(&self) -> Option<&dyn Files> {
        self.files.as_deref()
    }

    /// Runs a command for `actor`: lookup, validate, enabled, handler, commit, record. The actor is
    /// kept in the undo step and the transaction journal, never in an item file (SPEC 5.0.2).
    pub fn run(&mut self, id: &str, params: &Value, actor: &Actor) -> CmdResult {
        let Some(spec) = self.registry.get(id).copied() else {
            // `ui.*` commands live in the app window (ADR 0009 #9): headless they are disabled, not unknown.
            if id.split_once('.').is_some_and(|(area, _)| area == "ui") {
                return Err(CmdError::new(ErrorCode::Disabled, format!("{} is not available without the app window", clipped(id)))
                    .with_detail("reason", "headless"));
            }
            return Err(CmdError::new(ErrorCode::UnknownCommand, format!("unknown command {:?}", clipped(id))).with_detail("id", clipped(id)));
        };
        spec.params.validate(params)?;
        if spec.mutates {
            self.write_gate()?;
        }
        let enabled = catch_unwind(AssertUnwindSafe(|| (spec.enabled)(self))).map_err(|_| CmdError::internal())?;
        if let Some(reason) = enabled {
            return Err(CmdError::disabled(id, reason));
        }
        if spec.mutates && id != "text.insert" {
            self.edit.borrow_mut().coalesce = None;
        }
        self.drop_armed(id, spec.mutates);
        match spec.run {
            Handler::Apply(handler) => {
                let snapshot = self.edit.borrow().clone();
                let result = self.apply(&spec, handler, id, params, actor);
                if result.is_err() {
                    *self.edit.borrow_mut() = snapshot;
                }
                result
            }
            Handler::Undo => self.travel(true, actor),
            Handler::Redo => self.travel(false, actor),
            Handler::Rescan => {
                let empty = Map::new();
                self.rescan(params.as_object().unwrap_or(&empty))
            }
            Handler::Lifecycle(which) => {
                let empty = Map::new();
                let map = params.as_object().unwrap_or(&empty);
                catch_unwind(AssertUnwindSafe(|| workspace::run(self, which, map))).unwrap_or_else(|_| Err(CmdError::internal()))
            }
        }
    }

    /// The handler of an `Apply` command: stage, commit, record the undo step.
    fn apply(
        &mut self,
        spec: &crate::registry::CommandSpec,
        handler: fn(&mut Ctx<'_>, &Map<String, Value>) -> CmdResult,
        id: &str,
        params: &Value,
        actor: &Actor,
    ) -> CmdResult {
        // Held until the step is recorded (ADR 0007 #1); released on any return or panic.
        let _guard = if spec.mutates { self.locked()? } else { None };
        let empty = Map::new();
        let map = params.as_object().unwrap_or(&empty);
        let selected_before = self.edit.borrow().selection;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let mut ctx = Ctx::new(self, actor.clone());
            let value = handler(&mut ctx, map)?;
            let copies = conflicts::guard(&ctx, id, copy_path(id, map))?;
            let extra = ctx.take_extra();
            let noticed = ctx.take_noticed();
            Ok::<_, CmdError>((value, extra, ctx.into_staged(), copies, noticed))
        }));
        let (value, (typing, mid), staged, copies, noticed) = match outcome {
            Ok(r) => r?,
            Err(_) => return Err(CmdError::internal()),
        };
        // A command that only reads has reloaded what changed outside. One that writes records it
        // for the files it writes (`publish`); the next rescan finds the others.
        if !spec.mutates {
            self.reloaded(noticed);
        }
        let changes = self.commit(id, actor, staged)?;
        let selection = (selected_before, self.edit.borrow().selection);
        let step = Step { command: id.to_string(), actor: actor.clone(), changes, selection, copies };
        match typing {
            Some(t) => self.record_typing(step, t, mid),
            None => self.history.push(step),
        }
        self.say_trimmed();
        Ok(with_notices(value, std::mem::take(&mut self.dropped)))
    }

    /// Says, the first time, that old undo steps were dropped (SPEC 5.0.2).
    fn say_trimmed(&mut self) {
        if self.history.take_trim_notice() {
            let message = "Undo history is full (1,000 steps or 256 MiB): the oldest steps are being dropped";
            self.dropped.push(json!({ "code": "undo_history_trimmed", "message": message }));
        }
    }

    /// Records a typing step: it joins the previous one when `t.merge`; a command that converted
    /// the block makes two steps (the typed characters, then the conversion).
    fn record_typing(&mut self, step: Step, t: Typing, mid: Option<Staged>) {
        let merge = |h: &mut History, s: Step, merge: bool| if merge { h.merge_last(s) } else { h.push(s) };
        if t.converted {
            let one = match (step.changes.as_slice(), &mid) {
                ([c], Some((path, Some(bytes)))) if c.path == *path => Some((c.clone(), bytes.clone())),
                _ => None,
            };
            if let Some((c, bytes)) = one {
                let first = Change { path: c.path.clone(), before: c.before.clone(), after: Some(bytes.clone()) };
                let second = Change { path: c.path, before: Some(bytes), after: c.after };
                let (before, after) = step.selection;
                let typed = after.map(|s| Selection { from: t.typed_to, to: t.typed_to, ..s });
                let typing = Step {
                    command: step.command.clone(),
                    actor: step.actor.clone(),
                    changes: vec![first],
                    selection: (before, typed),
                    copies: Vec::new(),
                };
                merge(&mut self.history, typing, t.merge);
                self.history.push(Step {
                    command: step.command,
                    actor: step.actor,
                    changes: vec![second],
                    selection: (typed, after),
                    copies: Vec::new(),
                });
            } else {
                self.history.push(step);
            }
            self.edit.borrow_mut().coalesce = None;
            return;
        }
        let recorded = !step.changes.is_empty();
        merge(&mut self.history, step, t.merge);
        let at_ms = self.clock_ms();
        let undo_len = self.history.undo.len();
        self.edit.borrow_mut().coalesce =
            recorded.then_some(Coalesce { page: t.page, block: t.block, caret: t.caret, at_ms, chars: t.chars, undo_len });
    }

    /// Runs `commands` in order as one undo step: all of them or none (spec D-49). Every command
    /// is checked first (it exists, takes its parameters, is a command that edits files: not undo,
    /// redo or a workspace lifecycle command), so a refusal runs nothing. The batch then takes the
    /// write lock once, runs the handlers one after the other (each sees what the earlier ones
    /// staged), and commits everything as one transaction (one journal) before it releases the
    /// lock. When a command fails, nothing was written: the session is as it was and no undo step
    /// exists. The error names the command (`index` and `failedIndex`, 0-based, and `command`).
    /// One actor makes all the commands of a batch.
    pub fn batch(&mut self, commands: &[(String, Value)], actor: &Actor) -> Result<Vec<Value>, CmdError> {
        let at = |i: usize, id: &str, e: CmdError| {
            e.with_detail("index", i as u64).with_detail("failedIndex", i as u64).with_detail("command", clipped(id))
        };
        for (i, (id, params)) in commands.iter().enumerate() {
            let Some(spec) = self.registry.get(id).copied() else {
                let e = self.run(id, params, actor).err().unwrap_or_else(|| CmdError::new(ErrorCode::UnknownCommand, "unknown command"));
                return Err(at(i, id, e));
            };
            if !matches!(spec.run, Handler::Apply(_)) {
                let e = CmdError::invalid(None, format!("{} cannot run inside a batch", clipped(id)));
                return Err(at(i, id, e));
            }
            spec.params.validate(params).map_err(|e| at(i, id, e))?;
        }
        // Held until the step is recorded; released on any return or panic (ADR 0007 #1).
        let first = commands.first().map_or("", |c| c.0.as_str());
        let _guard = self.locked().map_err(|e| at(0, first, e))?;
        let snapshot = self.edit.borrow().clone();
        self.edit.borrow_mut().coalesce = None;
        self.pending = Some(Pending::default());
        let staged = self.stage_all(commands, actor);
        self.pending = None;
        let staging = match staged {
            Ok(s) => s,
            Err((i, e)) => {
                *self.edit.borrow_mut() = snapshot;
                return Err(at(i, &commands[i].0, e));
            }
        };
        let changes = match self.commit("batch", actor, staging.ops) {
            Ok(changes) => changes,
            Err(e) => {
                *self.edit.borrow_mut() = snapshot;
                // A commit error that names a path belongs to the last command that staged it.
                let last = commands.len().saturating_sub(1);
                let named = e.details.get("path").and_then(Value::as_str).and_then(|p| staging.owners.get(p).copied());
                let i = named.unwrap_or(last);
                return Err(at(i, commands.get(i).map_or("", |c| c.0.as_str()), e));
            }
        };
        if !changes.is_empty() {
            let selection = (snapshot.selection, self.edit.borrow().selection);
            self.history.push(Step { command: "batch".to_string(), actor: actor.clone(), changes, selection, copies: staging.copies });
            self.say_trimmed();
        }
        let mut results = staging.results;
        let notices = std::mem::take(&mut self.dropped);
        if let Some(last) = results.pop() {
            results.push(with_notices(last, notices));
        }
        Ok(results)
    }

    /// Runs the handlers of a batch without writing: each command's staged changes go to
    /// `pending`, where the next one reads them. Returns what they staged, or the failing
    /// command's index and error.
    fn stage_all(&mut self, commands: &[(String, Value)], actor: &Actor) -> Result<Staging, (usize, CmdError)> {
        let mut results = Vec::with_capacity(commands.len());
        let mut owners: HashMap<String, usize> = HashMap::new();
        let mut copies = Vec::new();
        for (i, (id, params)) in commands.iter().enumerate() {
            let (value, staged, removed) = self.stage_one(id, params, actor).map_err(|e| (i, e))?;
            copies.extend(removed);
            if let Some((path, _)) = staged.iter().find(|(p, _)| is_reserved(p)) {
                return Err((i, reserved(path)));
            }
            for (path, _) in &staged {
                owners.insert(path.clone(), i);
            }
            if let Some(pending) = &mut self.pending {
                pending.stage(staged);
            }
            results.push(value);
        }
        let ops = self.pending.take().map(Pending::into_ops).unwrap_or_default();
        Ok(Staging { results, ops, owners, copies })
    }

    /// One command of a batch: the gates of `run`, then the handler, under the batch's lock.
    fn stage_one(&mut self, id: &str, params: &Value, actor: &Actor) -> Result<(Value, Vec<Staged>, Vec<String>), CmdError> {
        let spec = self.registry.get(id).copied().ok_or_else(|| CmdError::new(ErrorCode::UnknownCommand, "unknown command"))?;
        let Handler::Apply(handler) = spec.run else {
            return Err(CmdError::invalid(None, format!("{} cannot run inside a batch", clipped(id))));
        };
        if spec.mutates {
            self.write_gate()?;
        }
        let enabled = catch_unwind(AssertUnwindSafe(|| (spec.enabled)(self))).map_err(|_| CmdError::internal())?;
        if let Some(reason) = enabled {
            return Err(CmdError::disabled(id, reason));
        }
        self.drop_armed(id, spec.mutates);
        let empty = Map::new();
        let map = params.as_object().unwrap_or(&empty);
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let mut ctx = Ctx::new(self, actor.clone());
            let value = handler(&mut ctx, map)?;
            let copies = conflicts::guard(&ctx, id, copy_path(id, map))?;
            Ok::<_, CmdError>((value, ctx.into_staged(), copies))
        }));
        match outcome {
            Ok(r) => r,
            Err(_) => Err(CmdError::internal()),
        }
    }

    /// What a running batch has staged for `path` (`Some(None)`: removed), for `Ctx::read`.
    pub(crate) fn pending_read(&self, path: &str) -> Option<Option<Vec<u8>>> {
        self.pending.as_ref().and_then(|p| p.get(path))
    }

    /// Takes the write lock for command `id` (none when no workspace is open), then recovers
    /// under it, and sweeps when the previous holder died without releasing (ADR 0007 #6, #7).
    fn locked(&mut self) -> Result<Option<WriteLock>, CmdError> {
        let taken = match &self.workspace {
            Some(ws) => ws.lock(&me(self.process), self.lock_wait).map(Some),
            None => Ok(None),
        };
        let guard = match taken {
            Ok(g) => g,
            Err(e) => {
                if e == LockError::Unsupported {
                    self.go_read_only(ReadOnlyReason::NoLock);
                }
                return Err(lock_error(e));
            }
        };
        self.recover_pending(guard.is_some())?;
        if let (Some(g), Some(ws)) = (&guard, &self.workspace)
            && g.stale().is_some()
        {
            workspace::sweep(self.roots(), ws);
        }
        Ok(guard)
    }

    /// Replays the journals (ADR 0008 #6) when a compensation or a journal removal left one
    /// (`recovery_pending`), and under the lock (`locked`) whenever there is one (ADR 0007 #7).
    /// A target it must leave alone makes the session read-only with reason `recovery`.
    fn recover_pending(&mut self, locked: bool) -> Result<(), CmdError> {
        if !self.recovery_pending && !locked {
            return Ok(());
        }
        let files: &mut dyn Files = self.files.as_deref_mut().ok_or_else(no_workspace)?;
        let found = catch_unwind(AssertUnwindSafe(|| recover(&mut *files))).map_err(|_| CmdError::internal())?;
        if found.journals > 0 {
            // The files changed under the session: what it read before is stale.
            self.seen.borrow_mut().clear();
            *self.search.borrow_mut() = SearchCache::default();
            self.start_index();
        }
        if found.failed.is_empty() {
            self.recovery_pending = false;
            return Ok(());
        }
        self.recovery_blocked = true;
        self.go_read_only(ReadOnlyReason::Recovery);
        Err(recovery_blocked(&found.failed))
    }

    /// Undo (`undo` true) or redo the newest step, if every file still holds what it left.
    fn travel(&mut self, undo: bool, actor: &Actor) -> CmdResult {
        let _guard = self.locked()?;
        self.edit.borrow_mut().armed = None;
        let files = self.files.as_deref().ok_or_else(no_workspace)?;
        let stack = if undo { &self.history.undo } else { &self.history.redo };
        let step = stack.back().ok_or_else(|| {
            if undo { CmdError::disabled("edit.undo", "nothing_to_undo") } else { CmdError::disabled("edit.redo", "nothing_to_redo") }
        })?;
        let expected = |c: &Change| if undo { c.after.clone() } else { c.before.clone() };
        let target = |c: &Change| if undo { c.before.clone() } else { c.after.clone() };
        for c in &step.changes {
            let now = safe_read(files, &c.path)?;
            let want = expected(c);
            // Where names ignore case, an absent path reads as the other spelling of itself.
            let twin = want.is_none()
                && now.is_some()
                && step.changes.iter().any(|o| o.path != c.path && case_folded(&o.path) == case_folded(&c.path) && expected(o) == now);
            if !twin {
                self.note_seen(&c.path, now.as_deref());
            }
            if now != want && !twin {
                return Err(CmdError::new(
                    ErrorCode::Conflict,
                    format!("{} changed since the command ran; nothing was {}", c.path, if undo { "undone" } else { "redone" }),
                )
                .with_detail("path", c.path.as_str()));
            }
        }
        self.check_copies(step, undo)?;
        let ops: Vec<Staged> = if undo {
            step.changes.iter().rev().map(|c| (c.path.clone(), target(c))).collect()
        } else {
            step.changes.iter().map(|c| (c.path.clone(), target(c))).collect()
        };
        let command = step.command.clone();
        let (before, after) = step.selection;
        self.commit(if undo { "edit.undo" } else { "edit.redo" }, actor, ops)?;
        // A step that moved the caret gives it back; any other leaves it where it is.
        if before != after {
            let back = if undo { before } else { after };
            if back.is_some() {
                self.edit.borrow_mut().selection = back;
            }
        }
        if undo {
            self.history.undone();
            Ok(with_notices(json!({ "undone": command }), std::mem::take(&mut self.dropped)))
        } else {
            self.history.redone();
            Ok(with_notices(json!({ "redone": command }), std::mem::take(&mut self.dropped)))
        }
    }

    /// Undo and redo never rewrite or delete a file that another file has since taken the id of.
    /// (A file that got markers since no longer holds what the step left, so it is refused
    /// already.) The redo of a copy's removal needs another copy still.
    fn check_copies(&self, step: &Step, undo: bool) -> Result<(), CmdError> {
        let view = self.current_view()?;
        let copies = rescan::copies(&view);
        let refused = |path: &str, reason: &str, what: &str| {
            Err(CmdError::new(ErrorCode::Conflict, format!("{what} {path}; nothing was changed"))
                .with_detail("reason", reason)
                .with_detail("path", path))
        };
        for c in &step.changes {
            let (now, target) = if undo { (&c.after, &c.before) } else { (&c.before, &c.after) };
            if now.is_none() || now == target {
                continue;
            }
            let others = view.get(&c.path).and_then(|f| f.item).and_then(|id| copies.get(&id));
            if target.is_none() && step.copies.contains(&c.path) {
                if others.is_none() {
                    return refused(&c.path, "last_copy", "no other file carries the id any more: the only copy is");
                }
            } else if others.is_some_and(|all| all.iter().any(|p| *p != c.path && !step.copies.iter().any(|gone| gone == p))) {
                return refused(&c.path, "duplicate_id", "another file carries the id of");
            }
        }
        Ok(())
    }

    /// Commits the staged changes (ADR 0003, 0008). The reserved-path check, the write gate and a
    /// pending recovery come first; then the plan reads every target, checks it against what the
    /// session last saw (`conflict`) and drops identical bytes. One change is one atomic write.
    /// Two or more through a journaled port are a journaled transaction (stage, journal, apply,
    /// remove the journal); a failure after the journal is written is compensated. Other ports
    /// restore the files already touched in reverse order. Returns the changes actually made.
    ///
    /// A change that removes one spelling of a path and writes another that differs only in case
    /// is made in two such steps, through a temporary name: where the file system ignores case,
    /// the two are one file, and writing the new one before removing the old would lose it.
    fn commit(&mut self, command: &str, actor: &Actor, ops: Vec<Staged>) -> Result<Vec<Change>, CmdError> {
        if let Some((path, _)) = ops.iter().find(|(p, _)| is_reserved(p)) {
            return Err(reserved(path));
        }
        if ops.is_empty() {
            return Ok(Vec::new());
        }
        self.write_gate()?;
        self.recover_pending(false)?;
        self.page_size_gate(command, &ops)?;
        let twins = case_twins(&ops);
        let changes = if twins.is_empty() { self.commit_step(command, actor, ops)? } else { self.commit_case_only(command, actor, ops, &twins)? };
        self.publish(actor, &changes);
        Ok(changes)
    }

    /// No command grows a page past 10 MiB (file-format §10). Undo and redo give back bytes that
    /// were on disk.
    fn page_size_gate(&self, command: &str, ops: &[Staged]) -> Result<(), CmdError> {
        if matches!(command, "edit.undo" | "edit.redo") {
            return Ok(());
        }
        for (path, bytes) in ops {
            let Some(len) = bytes.as_ref().map(Vec::len).filter(|n| *n > PAGE_FILE_MAX && rescan::is_page_path(path)) else { continue };
            let before = self.files.as_deref().and_then(|f| f.read(path).ok().flatten()).map_or(0, |b| b.len());
            if len > before {
                return Err(CmdError::invalid(None, format!("{path}: the page would be larger than 10 MiB; nothing was changed"))
                    .with_detail("reason", "pageTooLarge")
                    .with_detail("limit", PAGE_FILE_MAX as u64)
                    .with_detail("path", path.as_str()));
            }
        }
        Ok(())
    }

    /// Puts the changes of a committed command in the change feed and the snapshot. A file that
    /// was not what the session had last seen was first changed outside: that is its own record,
    /// and the older undo steps on it are dropped, with a notice.
    fn publish(&mut self, actor: &Actor, changes: &[Change]) {
        let id = self.workspace_id();
        let at_ms = self.clock_ms();
        let mut external = Vec::new();
        let mut own = Vec::new();
        let mut unnoticed = HashSet::new();
        for c in changes.iter().filter(|c| rescan::is_page_path(&c.path)) {
            let known = self.snapshot.get(&c.path).cloned();
            let before = c.before.as_deref().map(|b| Seen::of(None, &c.path, Some(b), id.as_deref(), 0));
            let outside = match (&known, &before) {
                (Some(known), Some(before)) => known.rev != before.rev,
                (Some(_), None) => true,
                // Without a whole view of the tree, an unknown file is not a new one.
                (None, Some(_)) => self.scanned,
                (None, None) => false,
            };
            if outside {
                external.push((c.path.clone(), known, before.clone()));
                unnoticed.insert(c.path.clone());
            }
            let stamp = self.files.as_deref().and_then(|f| f.stamp(&c.path).ok().flatten());
            let after = c.after.as_deref().map(|b| Seen::of(stamp, &c.path, Some(b), id.as_deref(), at_ms));
            own.push((c.path.clone(), before, after.clone()));
            rescan::note_written(&mut self.snapshot, &c.path, after);
        }
        let mut notices = Vec::new();
        if !unnoticed.is_empty() {
            let dropped = self.history.drop_touching(&unnoticed);
            notices = self.undo_notices(&dropped, &self.snapshot);
        }
        for (path, before, _) in &external {
            self.keep_due(path, before.as_ref(), &notices);
        }
        self.dropped.extend(notices);
        // Only a file that is new can make a duplicate here: the guard refuses the rest.
        let created = external.iter().chain(&own).any(|(_, before, after)| before.is_none() && after.is_some());
        let doubled = if created { rescan::duplicated(&self.snapshot) } else { HashSet::new() };
        self.feed.record(external, None, at_ms, &doubled);
        self.feed.record(own, Some(actor), at_ms, &doubled);
    }

    /// The two steps of a case-only rename: first the new files go to temporary names while the
    /// old ones are removed, then they take their names. A failure of the second takes the first
    /// back. A crash in between leaves every file whole, under its temporary name.
    fn commit_case_only(&mut self, command: &str, actor: &Actor, ops: Vec<Staged>, twins: &[Twin]) -> Result<Vec<Change>, CmdError> {
        let files = self.files.as_deref().ok_or_else(no_workspace)?;
        let mut temps = Vec::with_capacity(twins.len());
        for t in twins {
            temps.push(temporary_name(files, t)?);
        }
        let mut first = ops;
        let mut second = Vec::with_capacity(twins.len() * 2);
        for (t, temp) in twins.iter().zip(&temps) {
            if let Some(op) = first.iter_mut().find(|(p, _)| *p == t.new) {
                second.push((temp.clone(), None));
                second.push((t.new.clone(), op.1.clone()));
                op.0 = temp.clone();
            }
        }
        let mut changes = self.commit_step(command, actor, first)?;
        // A journal the first step could not remove is finished before anything else is written: its
        // recovery needs the temporaries where the first step left them.
        let done = match self.recover_pending(false).and_then(|()| self.commit_step(command, actor, second)) {
            Ok(more) => {
                changes.extend(more);
                changes.retain(|c| !temps.contains(&c.path));
                Ok(changes)
            }
            Err(e) => {
                let back = changes.into_iter().rev().map(|c| (c.path, c.before)).collect();
                // The way back has no two files that differ only in case: it is one step.
                Err(match self.recover_pending(false).and_then(|()| self.commit_step(command, actor, back)) {
                    Ok(_) => e,
                    Err(_) => e.with_detail("unrestored", json!(temps)),
                })
            }
        };
        // An index entry read through the other spelling would be listed twice: build it again.
        *self.search.borrow_mut() = SearchCache::default();
        self.start_index();
        done
    }

    fn commit_step(&mut self, command: &str, actor: &Actor, ops: Vec<Staged>) -> Result<Vec<Change>, CmdError> {
        let files: &mut dyn Files = self.files.as_deref_mut().ok_or_else(no_workspace)?;
        let seen = &self.seen;
        let plan = catch_unwind(AssertUnwindSafe(|| make_plan(&*files, seen, ops))).map_err(|_| CmdError::internal())??;
        if plan.is_empty() {
            return Ok(Vec::new());
        }
        // Before writing, so a commit that fails half-way is read again too.
        for p in &plan {
            self.search.get_mut().touch(&p.path);
        }
        if plan.len() >= 2 && files.journaled() {
            let txid = self.ids.get_mut().generate().map_err(id_error)?.to_string();
            let mut tx = Tx::new(txid, command, actor.clone(), plan);
            let error = match catch_unwind(AssertUnwindSafe(|| tx.run(&mut *files))) {
                Ok(Ok(cleared)) => {
                    if !cleared {
                        // Every target holds its after bytes; the next command removes the journal.
                        self.recovery_pending = true;
                    }
                    return Ok(self.committed(tx.plan));
                }
                Ok(Err(e)) => e,
                Err(_) => CmdError::internal(),
            };
            let ids = self.ids.get_mut();
            let (error, pending) =
                catch_unwind(AssertUnwindSafe(|| tx.fail(&mut *files, ids, error))).unwrap_or_else(|_| (CmdError::internal(), true));
            if pending {
                self.recovery_pending = true;
            }
            return Err(error);
        }
        let mut done: Vec<Staged> = Vec::new();
        match catch_unwind(AssertUnwindSafe(|| apply_direct(&mut *files, &plan, &mut done))) {
            Ok(Ok(())) => Ok(self.committed(plan)),
            outcome => {
                let error = match outcome {
                    Ok(Err(e)) => e,
                    _ => CmdError::internal(),
                };
                let unrestored = rollback(&mut *files, done);
                if unrestored.is_empty() {
                    Err(error)
                } else {
                    let mut e = error;
                    e.message = format!("{}; could not restore: {}", e.message, unrestored.join(", "));
                    Err(e.with_detail("unrestored", json!(unrestored)))
                }
            }
        }
    }

    /// The changes of a plan that is on disk now; what the session knows of them is their after
    /// bytes.
    fn committed(&mut self, plan: Vec<Planned>) -> Vec<Change> {
        let mut seen = self.seen.borrow_mut();
        plan.into_iter()
            .map(|p| {
                seen.insert(p.path.clone(), p.after.as_deref().map(digest));
                Change { path: p.path, before: p.before, after: p.after }
            })
            .collect()
    }
}

/// A file removed under one spelling and written under another that differs only in case.
struct Twin {
    old: String,
    new: String,
}

fn case_twins(ops: &[Staged]) -> Vec<Twin> {
    let removed: HashMap<String, &str> = ops.iter().filter(|(_, v)| v.is_none()).map(|(p, _)| (case_folded(p), p.as_str())).collect();
    ops.iter()
        .filter(|(_, v)| v.is_some())
        .filter_map(|(new, _)| {
            let old = removed.get(&case_folded(new)).filter(|old| **old != new.as_str())?;
            Some(Twin { old: (*old).to_string(), new: new.clone() })
        })
        .collect()
}

/// A free name for the twin's new file that differs from the old one by more than case: the first
/// component in which the two differ gets `-renaming` before its last `-` (where a page's short
/// id is, so the file still resolves by it).
fn temporary_name(files: &dyn Files, t: &Twin) -> Result<String, CmdError> {
    let mut parts: Vec<String> = t.new.split('/').map(str::to_string).collect();
    let at = t.old.split('/').zip(&parts).position(|(a, b)| a != b.as_str()).unwrap_or(0);
    let Some(name) = parts.get(at).cloned() else { return Err(CmdError::internal()) };
    let (head, tail) = match name.rfind('-').or_else(|| name.rfind('.')) {
        Some(i) => name.split_at(i),
        None => (name.as_str(), ""),
    };
    for n in 1..100 {
        if let Some(p) = parts.get_mut(at) {
            *p = format!("{head}-renaming{n}{tail}");
        }
        let candidate = parts.join("/");
        if safe_read(files, &candidate)?.is_none() {
            return Ok(candidate);
        }
    }
    Err(CmdError::new(ErrorCode::Io, "no free temporary name for the rename").with_detail("path", clipped(&t.new)))
}

/// `page.delete` with a `path` names the copy of a duplicated id to remove.
fn copy_path<'a>(id: &str, params: &'a Map<String, Value>) -> Option<&'a str> {
    params.get("path").and_then(Value::as_str).filter(|_| id == "page.delete")
}

/// `result` with `more` added to its `notices`.
fn with_notices(mut result: Value, more: Vec<Value>) -> Value {
    if !more.is_empty()
        && let Some(o) = result.as_object_mut()
        && let Some(list) = o.entry("notices").or_insert_with(|| Value::Array(Vec::new())).as_array_mut()
    {
        list.extend(more);
    }
    result
}

fn id_error(e: GenError) -> CmdError {
    CmdError::new(ErrorCode::Io, format!("no transaction id: {e}")).with_detail("reason", "id")
}

/// The refusal of a session whose recovery left targets alone (ADR 0008 #12).
fn recovery_blocked(paths: &[String]) -> CmdError {
    let mut e = CmdError::new(
        ErrorCode::ReadOnly,
        "the workspace is read-only (recovery needed): an interrupted change could not be completed; put the files back or remove the journal in .local/journal, then reopen",
    )
    .with_detail("reason", ReadOnlyReason::Recovery.as_str());
    if !paths.is_empty() {
        e = e.with_detail("paths", json!(paths));
    }
    e
}

/// Reads every target, checks it against what the session last saw and keeps the changes whose
/// bytes differ. Nothing is recorded as seen when a target is in conflict.
fn make_plan(files: &dyn Files, seen: &RefCell<HashMap<String, Option<String>>>, ops: Vec<Staged>) -> Result<Vec<Planned>, CmdError> {
    let mut read = Vec::with_capacity(ops.len());
    for (path, after) in ops {
        let before = files.read(&path)?;
        let now = before.as_deref().map(digest);
        if seen.borrow().get(&path).is_some_and(|was| *was != now) {
            return Err(CmdError::new(ErrorCode::Conflict, format!("{} changed since it was read; nothing was written", clipped(&path)))
                .with_detail("path", clipped(&path))
                .with_detail("reason", "changed"));
        }
        read.push((path, before, after, now));
    }
    let mut seen = seen.borrow_mut();
    let mut plan = Vec::with_capacity(read.len());
    for (path, before, after, now) in read {
        seen.insert(path.clone(), now);
        if before != after {
            plan.push(Planned { path, before, after });
        }
    }
    Ok(plan)
}

/// Writes and removes in order; `done` collects what was touched, for the rollback.
fn apply_direct(files: &mut dyn Files, plan: &[Planned], done: &mut Vec<Staged>) -> Result<(), CmdError> {
    for p in plan {
        // Noted first, so a write that fails half-way is restored too.
        done.push((p.path.clone(), p.before.clone()));
        match &p.after {
            Some(bytes) => files.write(&p.path, bytes)?,
            None => files.remove(&p.path)?,
        }
    }
    Ok(())
}

/// What a batch's handlers staged: their results, the changes (the last one per path winning)
/// and the command that staged each path last.
struct Staging {
    results: Vec<Value>,
    ops: Vec<Staged>,
    owners: HashMap<String, usize>,
    /// The copies of a duplicated id that the batch removes.
    copies: Vec<String>,
}

/// What the commands of a running batch staged: the last change per path, in order of first
/// staging.
#[derive(Default)]
struct Pending {
    order: Vec<String>,
    latest: HashMap<String, Option<Vec<u8>>>,
}

impl Pending {
    fn stage(&mut self, staged: Vec<Staged>) {
        for (path, bytes) in staged {
            if self.latest.insert(path.clone(), bytes).is_none() {
                self.order.push(path);
            }
        }
    }

    fn get(&self, path: &str) -> Option<Option<Vec<u8>>> {
        self.latest.get(path).cloned()
    }

    fn into_ops(mut self) -> Vec<Staged> {
        self.order.into_iter().filter_map(|p| self.latest.remove(&p).map(|bytes| (p, bytes))).collect()
    }
}

/// The refusal of a change under the cache or local folders.
fn reserved(path: &str) -> CmdError {
    CmdError::new(ErrorCode::Io, "the cache and local folders are reserved and cannot be changed by a command")
        .with_detail("reason", "reserved")
        .with_detail("path", clipped(path))
}

fn clipped(path: &str) -> String {
    path.chars().take(200).collect()
}

/// `Files::read` behind the panic backstop.
fn safe_read(files: &dyn Files, path: &str) -> Result<Option<Vec<u8>>, CmdError> {
    match catch_unwind(AssertUnwindSafe(|| files.read(path))) {
        Ok(r) => Ok(r?),
        Err(_) => Err(CmdError::internal()),
    }
}

/// Restores the touched files in reverse; returns the paths that could not be restored.
fn rollback(files: &mut dyn Files, journal: Vec<Staged>) -> Vec<String> {
    let mut unrestored = Vec::new();
    for (path, before) in journal.into_iter().rev() {
        let done = catch_unwind(AssertUnwindSafe(|| {
            // A file that already holds its old bytes (the failed write left it alone) is not touched.
            if files.read(&path).is_ok_and(|now| now == before) {
                return Ok(());
            }
            match &before {
                Some(bytes) => files.write(&path, bytes),
                None => files.remove(&path),
            }
        }));
        if !matches!(done, Ok(Ok(()))) {
            unrestored.push(path);
        }
    }
    unrestored
}

/// The two commits of a case-only rename over the disk port, which takes the journaled path.
#[cfg(test)]
mod case_only_tests {
    use super::*;
    use crate::files::FileError;
    use std::path::PathBuf;

    /// The disk port, failing once.
    struct Once {
        inner: Box<dyn Files>,
        /// Fails the rename that gives a file this name.
        rename_to: Option<&'static str>,
        /// Fails the first removal of a journal.
        journal_removal: bool,
    }

    fn refused(path: &str) -> FileError {
        FileError { path: path.to_string(), message: "simulated I/O error".to_string() }
    }

    impl Files for Once {
        fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
            self.inner.read(path)
        }
        fn read_head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, FileError> {
            self.inner.read_head(path, max)
        }
        fn list(&self, folder: &str) -> Result<Vec<crate::files::DirEntry>, FileError> {
            self.inner.list(folder)
        }
        fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
            self.inner.write(path, bytes)
        }
        fn remove(&mut self, path: &str) -> Result<(), FileError> {
            if self.journal_removal && path.starts_with(".local/journal/") {
                self.journal_removal = false;
                return Err(refused(path));
            }
            self.inner.remove(path)
        }
        fn stage(&mut self, path: &str, bytes: &[u8]) -> Result<String, FileError> {
            self.inner.stage(path, bytes)
        }
        fn rename(&mut self, from: &str, to: &str) -> Result<(), FileError> {
            if self.rename_to == Some(to) {
                self.rename_to = None;
                return Err(refused(to));
            }
            self.inner.rename(from, to)
        }
        fn journals(&self) -> Result<Vec<String>, FileError> {
            self.inner.journals()
        }
        fn journaled(&self) -> bool {
            self.inner.journaled()
        }
    }

    struct Project(PathBuf);

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const ID: &str = "01JDX3Q5A0Z9V8K3F9AAAAAAA1";
    const OLD: &str = "pages/Name-aaaaaaa1.md";
    const NEW: &str = "pages/name-aaaaaaa1.md";

    /// A workspace holding one page with a child, its session failing as `once` says.
    fn workspace(tag: &str, rename_to: Option<&'static str>, journal_removal: bool) -> (Project, PathBuf, Session) {
        let project = Project(std::env::temp_dir().join(format!("notecraft-case-only-{}-{tag}", std::process::id())));
        std::fs::create_dir_all(&project.0).unwrap();
        let mut s = Session::new(Registry::builtin());
        let made = s.run("workspace.create", &json!({ "path": project.0.to_str().unwrap() }), &Actor::app()).unwrap();
        let dir = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        std::fs::create_dir_all(dir.join("pages/Name-aaaaaaa1")).unwrap();
        std::fs::write(dir.join(OLD), format!("---\nid: {ID}\ntitle: name\n---\nbody\n")).unwrap();
        std::fs::write(dir.join("pages/Name-aaaaaaa1/data.csv"), "a,b\n").unwrap();
        let inner = s.files.take().unwrap();
        assert!(inner.journaled());
        s.files = Some(Box::new(Once { inner, rename_to, journal_removal }));
        (project, dir, s)
    }

    /// Every file below `pages/` with its bytes.
    fn pages(dir: &std::path::Path) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.join("pages")];
        while let Some(folder) = stack.pop() {
            for e in std::fs::read_dir(folder).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push((p.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    fn journals(s: &Session) -> usize {
        s.files.as_deref().unwrap().journals().unwrap().len()
    }

    fn rename(s: &mut Session) -> CmdResult {
        s.run("page.renameFile", &json!({ "page": ID }), &Actor::app())
    }

    #[test]
    fn a_failure_in_the_second_commit_takes_the_first_one_back() {
        let (_project, dir, mut s) = workspace("half", Some(NEW), false);
        let before = pages(&dir);
        rename(&mut s).unwrap_err();
        assert_eq!(pages(&dir), before);
        assert_eq!(journals(&s), 0);
        assert!(!s.can_undo() && !s.read_only());
    }

    #[test]
    fn a_journal_left_by_the_first_commit_is_recovered_before_the_second() {
        let (_project, dir, mut s) = workspace("journal", None, true);
        rename(&mut s).unwrap();
        let names: Vec<String> = pages(&dir).into_iter().map(|(p, _)| p).collect();
        assert_eq!(names, [NEW, "pages/name-aaaaaaa1/data.csv"]);
        assert_eq!(journals(&s), 0);
        assert!(!s.read_only());
    }
}

#[cfg(test)]
mod watch_tests {
    use super::*;
    use crate::files::{DirEntry, EntryKind, FileError};

    /// One file under `pages/`, on a file system that ignores case.
    struct AnyCase(&'static str);

    impl Files for AnyCase {
        fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
            Ok(path.eq_ignore_ascii_case(&format!("pages/{}", self.0)).then(|| b"same".to_vec()))
        }
        fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
            Ok((folder == "pages").then(|| DirEntry { name: self.0.to_string(), kind: EntryKind::File }).into_iter().collect())
        }
        fn write(&mut self, _path: &str, _bytes: &[u8]) -> Result<(), FileError> {
            Ok(())
        }
        fn remove(&mut self, _path: &str) -> Result<(), FileError> {
            Ok(())
        }
    }

    #[test]
    fn a_rename_that_only_changes_case_has_the_folder_read_again() {
        let mut session = Session::with_files(Registry::builtin(), Box::new(AnyCase("a.md")));
        session.snapshot.insert("pages/A.md".to_string(), Seen::of(None, "pages/A.md", Some(b"same"), None, 0));
        let scopes = session.rescan_scopes(["pages/A.md".to_string()]);
        assert_eq!(scopes.into_iter().collect::<Vec<_>>(), ["pages"]);
    }
}
