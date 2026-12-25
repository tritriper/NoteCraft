//! `workspace.rescan` (commands.md §2, US-L1-17): what changed under `pages/` since the session
//! last knew it. A bounded walk that reads and never writes; dot files and dot folders are not
//! looked at (file-format §9.2). External-change handling proper is US-L1-13.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use notecraft_md::frontmatter;
use notecraft_model::Id;
use notecraft_store::RelPath;
use serde_json::{Map, Value, json};

use crate::commands::page::rev_of;
use crate::conflicts;
use crate::error::{CmdError, ErrorCode};
use crate::files::{EntryKind, Files};
use crate::pages::{Adopted, CONFLICTED, ROOT, identify, strip_md, unnameable};
use notecraft_store::FILE_MAX_BYTES;

const MAX_DEPTH: usize = 64;
const MAX_ENTRIES: usize = 1_000_000;

/// As much of a file as the page scan reads.
const HEAD: usize = frontmatter::MAX_BYTES + 8;

/// How old a modification time has to be before size and time are trusted to mean unchanged: a
/// file written again within the granularity of its time would keep the same stamp.
const SETTLED_NS: u128 = 2_000_000_000;

/// One page file as last seen: what tells whether it changed, and what the change feed and the
/// conflict list need to know of it.
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    stamp: Option<String>,
    /// The stamp was old enough when the file was read to vouch for the bytes later.
    settled: bool,
    /// The id the file goes by.
    pub item: Option<Id>,
    /// The revision of the whole file.
    pub rev: Option<String>,
    /// It holds conflict markers.
    pub marked: bool,
    pub trashed: bool,
    pub title: Option<String>,
    /// Why its front matter cannot be read, when it cannot.
    pub unreadable: Option<&'static str>,
}

impl Seen {
    /// Of a file whose whole content is `bytes`. `now_ms` says whether the stamp can be trusted
    /// later; 0 when it cannot.
    pub fn of(stamp: Option<String>, path: &str, bytes: Option<&[u8]>, workspace_id: Option<&str>, now_ms: u64) -> Seen {
        let found = bytes.and_then(|b| identify(b.get(..HEAD).unwrap_or(b), path, workspace_id));
        // A file that could not be read has no state to keep.
        let settled = bytes.is_some() && is_settled(stamp.as_deref(), now_ms);
        let unreadable = match found.as_ref().and_then(|f| f.2) {
            Some(Adopted::Unreadable(reason)) => Some(reason),
            _ => None,
        };
        Seen {
            stamp,
            settled,
            item: found.as_ref().map(|f| f.0),
            rev: bytes.map(rev_of),
            marked: bytes.is_some_and(conflicts::marked),
            trashed: found.as_ref().and_then(|f| f.1.trashed.as_deref()).is_some_and(frontmatter::is_trashed_value),
            title: found.and_then(|f| f.1.title),
            unreadable,
        }
    }

    /// Of a file that cannot be read whole, a huge one: what its head says it is, and whether
    /// it is conflicted, wherever the markers lie.
    fn unread(files: &dyn Files, stamp: Option<String>, path: &str, workspace_id: Option<&str>, now_ms: u64) -> Seen {
        // Only for a file too big to be read at all: any other read that failed is tried again.
        let size = stamp.as_deref().and_then(|s| s.split(':').next()).and_then(|n| n.parse::<u64>().ok());
        let settled = size.is_some_and(|n| n > FILE_MAX_BYTES) && is_settled(stamp.as_deref(), now_ms);
        let head = files.read_head(path, HEAD).ok().flatten();
        let mut seen = Seen::of(stamp, path, None, workspace_id, 0);
        if let Some((id, meta, adopted)) = head.and_then(|h| identify(&h, path, workspace_id)) {
            seen.item = Some(id);
            seen.trashed = meta.trashed.as_deref().is_some_and(frontmatter::is_trashed_value);
            seen.title = meta.title;
            seen.unreadable = match adopted {
                Some(Adopted::Unreadable(reason)) => Some(reason),
                _ => None,
            };
        }
        // Kept while the size and the time stay, so that a huge file is not read on every walk.
        match files.marked(path) {
            Ok(marked) => (seen.marked, seen.settled) = (marked, settled),
            Err(_) => seen.marked = false,
        }
        seen
    }

    /// The bytes decide: a touch or a checkout that only moves the modification time is no change.
    pub(crate) fn same(&self, other: &Seen) -> bool {
        self.rev == other.rev
    }
}

/// Whether `stamp` is old enough to vouch for the content later; a time of 0 is one not known.
fn is_settled(stamp: Option<&str>, now_ms: u64) -> bool {
    let modified = stamp.and_then(|s| s.rsplit(':').next()).and_then(|n| n.parse::<u128>().ok());
    modified.is_some_and(|m| m > 0 && m.saturating_add(SETTLED_NS) < u128::from(now_ms) * 1_000_000)
}

/// A file that a command found changed outside: its path and what is there now.
pub(crate) type Noticed = (String, Option<Seen>);

/// Page files by workspace-relative path.
pub(crate) type Snapshot = BTreeMap<String, Seen>;

pub(crate) fn is_page_path(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some(ROOT) && strip_md(path).is_some() && parts.all(|p| !p.starts_with('.'))
}

/// Keeps the snapshot in step with a change the session made itself.
pub(crate) fn note_written(snapshot: &mut Snapshot, path: &str, after: Option<Seen>) {
    if !is_page_path(path) {
        return;
    }
    match after {
        Some(file) => snapshot.insert(path.to_string(), file),
        None => snapshot.remove(path),
    };
}

/// The page files now, and how many of them were read. A file whose size and modification time
/// are those of `before` is not read again.
pub(crate) fn walk(files: &dyn Files, workspace_id: Option<&str>, before: &Snapshot, now_ms: u64) -> Result<(Snapshot, usize), CmdError> {
    walk_below(files, workspace_id, before, now_ms, ROOT)
}

/// [`walk`] of the folder `top` and what lies below it.
pub(crate) fn walk_below(
    files: &dyn Files,
    workspace_id: Option<&str>,
    before: &Snapshot,
    now_ms: u64,
    top: &str,
) -> Result<(Snapshot, usize), CmdError> {
    let limit = || CmdError::new(ErrorCode::Io, "the page tree is too large to scan").with_detail("reason", "scan_limit");
    let mut out = Snapshot::new();
    let mut stack = vec![(top.to_string(), top.matches('/').count())];
    let (mut count, mut reads) = (0usize, 0usize);
    while let Some((folder, depth)) = stack.pop() {
        let entries = files.list(&folder)?;
        count += entries.len();
        if count > MAX_ENTRIES {
            return Err(limit());
        }
        for e in entries.into_iter().filter(|e| !e.name.starts_with('.')) {
            let path = format!("{folder}/{}", e.name);
            match e.kind {
                EntryKind::Dir if unnameable(&path) => {}
                EntryKind::Dir if depth < MAX_DEPTH => stack.push((path, depth + 1)),
                EntryKind::Dir => return Err(limit()),
                EntryKind::File if strip_md(&e.name).is_some() && !unnameable(&path) => {
                    let stamp = files.stamp(&path).ok().flatten();
                    let file = match before.get(&path).filter(|s| s.settled && s.stamp.is_some() && s.stamp == stamp) {
                        Some(known) => known.clone(),
                        None => {
                            reads += 1;
                            let bytes = files.read(&path).ok().flatten();
                            match bytes {
                                Some(bytes) => Seen::of(stamp, &path, Some(&bytes), workspace_id, now_ms),
                                None => Seen::unread(files, stamp, &path, workspace_id, now_ms),
                            }
                        }
                    };
                    out.insert(path, file);
                }
                EntryKind::File | EntryKind::Other => {}
            }
        }
    }
    Ok((out, reads))
}

/// The reason [`unopenable`] files are reported with.
pub(crate) const BAD_NAME: &str = "name";

/// The Markdown files and folders of the page tree that are not opened because of their names (a
/// colon, a Windows device name, a trailing dot). Bounded like the walk; a folder that cannot be
/// listed adds nothing.
pub(crate) fn unopenable(files: &dyn Files) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(ROOT.to_string(), 0)];
    let mut count = 0usize;
    while let Some((folder, depth)) = stack.pop() {
        let entries = files.list(&folder).unwrap_or_default();
        count += entries.len();
        if count > MAX_ENTRIES {
            break;
        }
        for e in entries.into_iter().filter(|e| !e.name.starts_with('.')) {
            let path = format!("{folder}/{}", e.name);
            match e.kind {
                EntryKind::Dir if unnameable(&path) => out.push(path),
                EntryKind::Dir if depth < MAX_DEPTH => stack.push((path, depth + 1)),
                EntryKind::File if strip_md(&e.name).is_some() && unnameable(&path) => out.push(path),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// The files of the page tree: those of a database folder are rows, not pages.
fn pages_of(snapshot: &Snapshot) -> impl Iterator<Item = (&String, &Seen)> {
    let databases: HashSet<&str> = snapshot.keys().filter_map(|p| p.strip_suffix("/database.md")).collect();
    snapshot.iter().filter(move |(path, _)| !path.match_indices('/').any(|(at, _)| path.get(..at).is_some_and(|dir| databases.contains(dir))))
}

/// The paths of the files of each id that more than one file carries.
pub(crate) fn copies(snapshot: &Snapshot) -> HashMap<Id, Vec<&str>> {
    let mut by_id: HashMap<Id, Vec<&str>> = HashMap::new();
    for (path, file) in pages_of(snapshot) {
        if let Some(id) = file.item {
            by_id.entry(id).or_default().push(path);
        }
    }
    by_id.retain(|_, paths| paths.len() > 1);
    by_id
}

/// The paths of the files whose id is not theirs alone.
pub(crate) fn duplicated(snapshot: &Snapshot) -> HashSet<String> {
    copies(snapshot).into_values().flatten().map(str::to_string).collect()
}

/// The conflicted files, in path order.
pub(crate) fn conflicted(snapshot: &Snapshot) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = snapshot.iter().filter(|(_, f)| f.marked).map(|(p, _)| p.clone()).collect();
    out.extend(duplicated(snapshot));
    out
}

/// The files whose metadata cannot be read, with the reason. A conflicted page is reported as a
/// conflict, not here.
pub(crate) fn unreadable(snapshot: &Snapshot) -> impl Iterator<Item = (&str, &'static str)> {
    pages_of(snapshot).filter_map(|(path, f)| Some((path.as_str(), f.unreadable.filter(|r| *r != CONFLICTED)?)))
}

/// The `paths` parameter: the files and folders to look at, or everything.
pub(crate) struct Scope(Option<Vec<String>>);

impl Scope {
    pub fn parse(params: &Map<String, Value>) -> Result<Scope, CmdError> {
        let Some(list) = params.get("paths").and_then(Value::as_array) else { return Ok(Scope(None)) };
        let paths = list
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let text = v.as_str().unwrap_or_default();
                RelPath::parse(text).map(|p| p.as_str().to_string()).map_err(|e| {
                    let field = format!("paths.{i}");
                    CmdError::invalid(Some(&field), format!("{field}: not a path inside the workspace: {e}"))
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Scope(Some(paths)))
    }

    pub fn holds(&self, path: &str) -> bool {
        self.0
            .as_ref()
            .is_none_or(|list| list.iter().any(|p| path.strip_prefix(p.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))))
    }
}

/// What a rescan found, within its scope.
pub(crate) struct Found {
    pub now: Snapshot,
    changed: Vec<String>,
    added: Vec<String>,
    removed: Vec<String>,
    conflicts: BTreeSet<String>,
    pub notices: Vec<Value>,
}

impl Found {
    /// The files that are not what the session knew.
    pub fn reloaded(&self) -> impl Iterator<Item = &String> {
        self.changed.iter().chain(&self.added).chain(&self.removed)
    }

    /// Lists `path` for what became of it since it was last reported: `existed` then.
    pub fn report(&mut self, path: &str, existed: bool) {
        for list in [&mut self.changed, &mut self.added, &mut self.removed] {
            list.retain(|p| p != path);
        }
        let list = match (existed, self.now.contains_key(path)) {
            (true, true) => &mut self.changed,
            (false, true) => &mut self.added,
            (true, false) => &mut self.removed,
            (false, false) => return,
        };
        list.push(path.to_string());
        list.sort();
    }

    pub fn to_json(&self) -> Value {
        let mut out = json!({ "changed": self.changed, "added": self.added, "removed": self.removed, "conflicts": self.conflicts });
        if !self.notices.is_empty()
            && let Some(o) = out.as_object_mut()
        {
            o.insert("notices".to_string(), Value::Array(self.notices.clone()));
        }
        out
    }
}

pub(crate) fn run(files: &dyn Files, workspace_id: &str, before: &Snapshot, scope: &Scope, now_ms: u64) -> Result<(Found, usize), CmdError> {
    let (now, reads) = walk(files, Some(workspace_id), before, now_ms)?;
    let (mut changed, mut added, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    for (path, file) in now.iter().filter(|(p, _)| scope.holds(p)) {
        match before.get(path) {
            None => added.push(path.clone()),
            Some(old) if !old.same(file) => changed.push(path.clone()),
            Some(_) => {}
        }
    }
    removed.extend(before.keys().filter(|p| scope.holds(p) && !now.contains_key(*p)).cloned());
    let conflicts = conflicted(&now).into_iter().filter(|p| scope.holds(p)).collect();
    let notices = crate::workspace::notices_of(Ok(unreadable(&now)));
    Ok((Found { now, changed, added, removed, conflicts, notices }, reads))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{DirEntry, FileError};
    use std::cell::Cell;

    /// One file with an old stamp whose first read fails.
    struct Held {
        refuse: Cell<bool>,
        stamp: &'static str,
    }

    impl Files for Held {
        fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
            if self.refuse.replace(false) {
                return Err(FileError { path: path.to_string(), message: "held".to_string() });
            }
            Ok(Some(b"<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n".to_vec()))
        }
        fn stamp(&self, _path: &str) -> Result<Option<String>, FileError> {
            Ok(Some(self.stamp.to_string()))
        }
        fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
            Ok((folder == ROOT).then(|| DirEntry { name: "a.md".to_string(), kind: EntryKind::File }).into_iter().collect())
        }
        fn write(&mut self, _path: &str, _bytes: &[u8]) -> Result<(), FileError> {
            Ok(())
        }
        fn remove(&mut self, _path: &str) -> Result<(), FileError> {
            Ok(())
        }
    }

    #[test]
    fn a_read_that_failed_or_a_time_that_is_unknown_is_read_again() {
        for (stamp, refuse) in [("30:1000", true), ("30:0", false)] {
            let files = Held { refuse: Cell::new(refuse), stamp };
            let (first, _) = walk(&files, None, &Snapshot::new(), 1_000_000).unwrap();
            let (second, reads) = walk(&files, None, &first, 1_000_000).unwrap();
            assert_eq!(reads, 1, "{stamp}");
            assert!(second.values().all(|f| f.marked), "{stamp}");
        }
    }
}
