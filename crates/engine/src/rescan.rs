//! `workspace.rescan` (commands.md §2, US-L1-17): what changed under `pages/` since the session
//! last knew it. A bounded walk that reads and never writes; dot files and dot folders are not
//! looked at (file-format §9.2). External-change handling proper is US-L1-13.

use std::collections::{BTreeMap, BTreeSet};

use notecraft_md::frontmatter;
use notecraft_store::{RelPath, digest};
use serde_json::{Map, Value, json};

use crate::error::{CmdError, ErrorCode};
use crate::files::{EntryKind, Files};
use crate::pages::{ROOT, Source, scan_source, strip_md, unnameable};

const MAX_DEPTH: usize = 64;
const MAX_ENTRIES: usize = 1_000_000;

/// The bytes of a file the snapshot hashes: as much as the page scan reads, so that opening a
/// workspace never reads whole large files.
const HEAD: usize = frontmatter::MAX_BYTES + 8;

/// One page file as last seen: its size and modification time, and the digest of its first
/// [`HEAD`] bytes (all of it for most pages).
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    stamp: Option<String>,
    /// `None` when the file could not be read.
    head: Option<String>,
    /// The digest covers the whole file.
    whole: bool,
}

impl Seen {
    fn of(stamp: Option<String>, head: Option<&[u8]>) -> Seen {
        let whole = head.is_some_and(|b| b.len() < HEAD);
        Seen { stamp, head: head.map(|b| digest(b.get(..HEAD).unwrap_or(b))), whole }
    }

    /// The bytes decide when the digest covers them all: a touch or a checkout that only moves
    /// the modification time is no change. A larger file also compares the stamp.
    fn same(&self, other: &Seen) -> bool {
        self.head == other.head && ((self.whole && other.whole) || self.stamp == other.stamp)
    }
}

/// Page files by workspace-relative path.
pub(crate) type Snapshot = BTreeMap<String, Seen>;

fn seen(files: &dyn Files, path: &str) -> Seen {
    Seen::of(files.stamp(path).ok().flatten(), files.read_head(path, HEAD).ok().flatten().as_deref())
}

fn is_page_path(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some(ROOT) && strip_md(path).is_some() && parts.all(|p| !p.starts_with('.'))
}

/// Keeps the snapshot in step with a change the session made itself.
pub(crate) fn note_written(snapshot: &mut Snapshot, files: Option<&dyn Files>, path: &str, after: Option<&[u8]>) {
    if !is_page_path(path) {
        return;
    }
    match (after, files) {
        (Some(bytes), Some(files)) => snapshot.insert(path.to_string(), Seen::of(files.stamp(path).ok().flatten(), Some(bytes))),
        _ => snapshot.remove(path),
    };
}

/// Every page file now.
pub(crate) fn snapshot(files: &dyn Files) -> Result<Snapshot, CmdError> {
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
                    let file = seen(files, &path);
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
    notices: Vec<Value>,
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
struct Through<'a>(&'a dyn Files);

impl Source for Through<'_> {
    fn entries(&self, folder: &str) -> Result<Vec<crate::files::DirEntry>, CmdError> {
        Ok(self.0.list(folder)?)
    }

    fn head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, CmdError> {
        Ok(self.0.read_head(path, max)?)
    }
}

pub(crate) fn run(files: &dyn Files, workspace_id: &str, before: &Snapshot, scope: &Scope) -> Result<Found, CmdError> {
    let now = snapshot(files)?;
    let (mut changed, mut added, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    for (path, file) in now.iter().filter(|(p, _)| scope.holds(p)) {
        match before.get(path) {
            None => added.push(path.clone()),
            Some(old) if !old.same(file) => changed.push(path.clone()),
            Some(_) => {}
        }
    }
    removed.extend(before.keys().filter(|p| scope.holds(p) && !now.contains_key(*p)).cloned());
    // Unlike the comparison, this reads each file whole: markers can be anywhere in it.
    let marked = |path: &String| files.read(path).ok().flatten().is_some_and(|b| frontmatter::has_conflict_markers(&String::from_utf8_lossy(&b)));
    let mut conflicts: BTreeSet<String> = now.keys().filter(|p| scope.holds(p) && marked(p)).cloned().collect();
    // Two files with one id are a conflict too (file-format §11).
    let tree = scan_source(&Through(files), Some(workspace_id));
    if let Ok(tree) = &tree {
        let mut by_id: BTreeMap<_, Vec<&str>> = BTreeMap::new();
        for page in &tree.pages {
            by_id.entry(page.id).or_default().push(page.path.as_str());
        }
        conflicts.extend(by_id.values().filter(|v| v.len() > 1).flatten().filter(|p| scope.holds(p)).map(|p| p.to_string()));
    }
    let notices = crate::workspace::notices_of(tree);
    Ok(Found { now, changed, added, removed, conflicts, notices })
}
