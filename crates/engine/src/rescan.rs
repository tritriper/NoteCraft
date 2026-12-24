//! `workspace.rescan` (commands.md §2, US-L1-17): what changed under `pages/` since the session
//! last knew it. A bounded walk that reads and never writes; dot files and dot folders are not
//! looked at (file-format §9.2). External-change handling proper is US-L1-13.

use std::collections::{BTreeMap, BTreeSet};

use notecraft_md::frontmatter;
use notecraft_model::Id;
use notecraft_store::{RelPath, digest};
use serde_json::{Map, Value, json};

use crate::commands::page::rev_of;
use crate::conflicts;
use crate::error::{CmdError, ErrorCode};
use crate::files::{EntryKind, Files};
use crate::pages::{ROOT, Source, Tree, identify, scan_source, strip_md, unnameable};

const MAX_DEPTH: usize = 64;
const MAX_ENTRIES: usize = 1_000_000;

/// As much of a file as the page scan reads.
const HEAD: usize = frontmatter::MAX_BYTES + 8;

/// One page file as last seen: what tells whether it changed, and what the change feed and the
/// conflict list need to know of it.
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    stamp: Option<String>,
    /// The digest of the first [`HEAD`] bytes; `None` when the file could not be read.
    head: Option<String>,
    /// The head is the whole file.
    whole: bool,
    /// The id the file goes by.
    pub item: Option<Id>,
    /// The revision of the whole file.
    pub rev: Option<String>,
    /// It holds conflict markers.
    pub marked: bool,
    pub trashed: bool,
    pub title: Option<String>,
}

impl Seen {
    /// Of a file whose whole content is `bytes`.
    pub fn of(stamp: Option<String>, path: &str, bytes: Option<&[u8]>, workspace_id: Option<&str>) -> Seen {
        let head = bytes.map(|b| b.get(..HEAD).unwrap_or(b));
        let found = head.and_then(|h| identify(h, path, workspace_id));
        Seen {
            stamp,
            head: head.map(digest),
            whole: bytes.is_some_and(|b| b.len() < HEAD),
            item: found.as_ref().map(|f| f.0),
            rev: bytes.map(rev_of),
            marked: bytes.is_some_and(conflicts::marked),
            trashed: found.as_ref().and_then(|f| f.1.trashed.as_deref()).is_some_and(frontmatter::is_trashed_value),
            title: found.and_then(|f| f.1.title),
        }
    }

    /// The bytes decide when the head is all of them: a touch or a checkout that only moves
    /// the modification time is no change. A larger file also compares the stamp.
    fn same(&self, other: &Seen) -> bool {
        self.head == other.head && ((self.whole && other.whole) || self.stamp == other.stamp)
    }

    pub fn stamp(&self) -> Option<&str> {
        self.stamp.as_deref()
    }
}

/// Page files by workspace-relative path.
pub(crate) type Snapshot = BTreeMap<String, Seen>;

/// Reads the whole file (a page is at most 10 MiB): markers can be anywhere in it.
fn seen(files: &dyn Files, path: &str, workspace_id: Option<&str>) -> Seen {
    let bytes = files.read(path).ok().flatten();
    Seen::of(files.stamp(path).ok().flatten(), path, bytes.as_deref(), workspace_id)
}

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

/// Every page file now.
pub(crate) fn snapshot(files: &dyn Files, workspace_id: Option<&str>) -> Result<Snapshot, CmdError> {
    let limit = || CmdError::new(ErrorCode::Io, "the page tree is too large to scan").with_detail("reason", "scan_limit");
    let mut out = Snapshot::new();
    let mut stack = vec![(ROOT.to_string(), 0usize)];
    let mut count = 0usize;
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
                    let file = seen(files, &path, workspace_id);
                    out.insert(path, file);
                }
                EntryKind::File | EntryKind::Other => {}
            }
        }
    }
    Ok(out)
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

    fn holds(&self, path: &str) -> bool {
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

/// The page files as they are, for the folder listing of a scan that reads through `files`.
pub(crate) struct Through<'a>(pub &'a dyn Files);

impl Source for Through<'_> {
    fn entries(&self, folder: &str) -> Result<Vec<crate::files::DirEntry>, CmdError> {
        Ok(self.0.list(folder)?)
    }

    fn head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, CmdError> {
        Ok(self.0.read_head(path, max)?)
    }
}

/// The conflicted files of a snapshot and its tree, in path order.
pub(crate) fn conflicted(now: &Snapshot, tree: Option<&Tree>) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = now.iter().filter(|(_, f)| f.marked).map(|(p, _)| p.clone()).collect();
    if let Some(tree) = tree {
        out.extend(conflicts::duplicated(tree));
    }
    out
}

pub(crate) fn run(files: &dyn Files, workspace_id: &str, before: &Snapshot, scope: &Scope) -> Result<Found, CmdError> {
    let now = snapshot(files, Some(workspace_id))?;
    let (mut changed, mut added, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    for (path, file) in now.iter().filter(|(p, _)| scope.holds(p)) {
        match before.get(path) {
            None => added.push(path.clone()),
            Some(old) if !old.same(file) => changed.push(path.clone()),
            Some(_) => {}
        }
    }
    removed.extend(before.keys().filter(|p| scope.holds(p) && !now.contains_key(*p)).cloned());
    let tree = scan_source(&Through(files), Some(workspace_id));
    let conflicts = conflicted(&now, tree.as_ref().ok()).into_iter().filter(|p| scope.holds(p)).collect();
    let notices = crate::workspace::notices_of(tree);
    Ok(Found { now, changed, added, removed, conflicts, notices })
}
