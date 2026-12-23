//! The session's side of search (US-L1-10): what the `search` crate's index holds, how it follows
//! the files, and `workspace.rescan`.
//!
//! The index is in memory and built by the first search of a session. A commit marks the files it
//! touches; the next search reads them again, so a search is never stale after one's own change.
//! Changes made outside the session are taken in by `workspace.rescan`.

use std::collections::{BTreeSet, HashMap, HashSet};

use notecraft_md::frontmatter;
use notecraft_model::Id;
use notecraft_search::{Doc, Index, Options, Query};
use notecraft_store::{RelPath, digest};
use serde_json::{Map, Value, json};

use crate::ctx::{Ctx, no_workspace};
use crate::error::{CmdError, CmdResult};
use crate::files::{DirEntry, Files};
use crate::pages::{ROOT, Source, scan_source, strip_md};
use crate::session::Session;

/// The most bytes of a page that are indexed (the page file limit, file-format §10).
const FILE_MAX: usize = 10 << 20;
/// How far up a breadcrumb or a trash check walks.
const DEPTH_MAX: usize = 64;

struct Info {
    id: Id,
    title: String,
    trashed: bool,
    conflicted: bool,
    digest: String,
}

/// The index and what the engine knows of each indexed file, by workspace-relative path.
#[derive(Default)]
pub(crate) struct SearchState {
    index: Index,
    pages: HashMap<String, Info>,
    /// The path of the page whose child folder is the key.
    by_dir: HashMap<String, String>,
    /// Files changed since they were indexed.
    dirty: BTreeSet<String>,
}

/// Whether a file at `path` can be a page.
fn is_page_path(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some(ROOT)
        && strip_md(path).is_some()
        && path.rsplit('/').next() != Some("database.md")
        && parts.all(|p| !p.is_empty() && !p.starts_with('.'))
}

/// One file's bytes as a source, to read its head the way the page scan does.
struct Bytes<'a>(&'a [u8]);

impl Source for Bytes<'_> {
    fn entries(&self, _folder: &str) -> Result<Vec<DirEntry>, CmdError> {
        Ok(Vec::new())
    }

    fn head(&self, _path: &str, max: usize) -> Result<Option<Vec<u8>>, CmdError> {
        Ok(Some(self.0.iter().take(max).copied().collect()))
    }
}

/// The port of a session, for a scan outside a command.
struct Port<'a>(&'a dyn Files);

impl Source for Port<'_> {
    fn entries(&self, folder: &str) -> Result<Vec<DirEntry>, CmdError> {
        Ok(self.0.list(folder)?)
    }

    fn head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, CmdError> {
        Ok(self.0.read_head(path, max)?)
    }
}

impl SearchState {
    fn forget(&mut self, path: &str) {
        self.index.remove(path);
        self.pages.remove(path);
        if let Some(dir) = strip_md(path)
            && self.by_dir.get(dir).is_some_and(|p| p == path)
        {
            self.by_dir.remove(dir);
        }
    }

    /// Reads `path` again; a file that is gone, cannot be read or is not a page is forgotten.
    fn load(&mut self, src: &dyn Source, path: &str, workspace_id: Option<&str>, modified: u64) {
        self.forget(path);
        let Ok(Some(bytes)) = src.head(path, FILE_MAX) else { return };
        let head = Bytes(&bytes);
        let Some(page) = crate::pages::read_page(&head, path, workspace_id) else { return };
        let (id, meta, _) = page;
        let text = String::from_utf8_lossy(&bytes);
        let (_, body) = frontmatter::split_front_matter(&text);
        let title = meta.title.clone().unwrap_or_default();
        self.index.upsert(path, Doc { title: &title, body, modified });
        let info = Info {
            id,
            title,
            trashed: meta.trashed.as_deref().is_some_and(frontmatter::is_trashed_value),
            conflicted: frontmatter::has_conflict_markers(&text),
            digest: digest(&bytes),
        };
        self.pages.insert(path.to_owned(), info);
        if let Some(dir) = strip_md(path) {
            self.by_dir.insert(dir.to_owned(), path.to_owned());
        }
    }

    /// Indexes every page `src` lists.
    fn build(src: &dyn Source, workspace_id: Option<&str>, files: &dyn Files) -> Result<SearchState, CmdError> {
        let mut state = SearchState::default();
        for page in scan_source(src, workspace_id)?.pages {
            state.load(src, &page.path, workspace_id, files.modified(&page.path).unwrap_or(0));
        }
        Ok(state)
    }

    fn refresh(&mut self, src: &dyn Source, workspace_id: Option<&str>, files: &dyn Files) {
        for path in std::mem::take(&mut self.dirty) {
            self.load(src, &path, workspace_id, files.modified(&path).unwrap_or(0));
        }
    }

    /// The pages above `path`, nearest first.
    fn ancestors(&self, path: &str) -> impl Iterator<Item = &Info> {
        let parent = |p: &str| p.rsplit_once('/').and_then(|(folder, _)| self.by_dir.get(folder)).cloned();
        std::iter::successors(parent(path), move |p| parent(p)).take(DEPTH_MAX).filter_map(|p| self.pages.get(&p))
    }

    /// In the trash, itself or through a page above it.
    fn hidden(&self, path: &str) -> bool {
        self.pages.get(path).is_some_and(|i| i.trashed) || self.ancestors(path).any(|i| i.trashed)
    }

    fn results(&self, query: &Query, options: Options, include_trashed: bool) -> Vec<Value> {
        let keep = |path: &str| include_trashed || !self.hidden(path);
        let found = self.index.search(query, options, &keep);
        found
            .hits
            .into_iter()
            .filter_map(|hit| {
                let info = self.pages.get(&hit.key)?;
                let mut above: Vec<&str> = self.ancestors(&hit.key).map(|i| i.title.as_str()).collect();
                above.reverse();
                let ranges: Vec<Value> = hit.ranges.iter().map(|(a, b)| json!([a, b])).collect();
                Some(json!({
                    "item": info.id.to_string(),
                    "kind": "page",
                    "title": info.title,
                    "breadcrumb": above.join(" / "),
                    "score": hit.score,
                    "snippet": hit.snippet,
                    "ranges": ranges,
                }))
            })
            .collect()
    }
}

/// Marks a file the session is about to change.
pub(crate) fn touch(state: &mut Option<SearchState>, path: &str) {
    if let Some(s) = state
        && is_page_path(path)
    {
        s.dirty.insert(path.to_owned());
    }
}

fn workspace_id(session: &Session) -> Option<String> {
    session.workspace().map(|w| w.manifest().id_text.clone())
}

/// The results of `search.query`, building or refreshing the session's index first.
pub(crate) fn query(ctx: &Ctx<'_>, query: &Query, options: Options, include_trashed: bool) -> Result<Vec<Value>, CmdError> {
    let session = ctx.session();
    let files = session.files().ok_or_else(no_workspace)?;
    let id = workspace_id(session);
    // Inside a batch the earlier commands have only staged their changes: index what they made,
    // for this search alone.
    if !session.pending_changes().is_empty() {
        return Ok(SearchState::build(ctx, id.as_deref(), files)?.results(query, options, include_trashed));
    }
    let mut cached = session.search_state().borrow_mut();
    let state = match cached.take() {
        Some(mut state) => {
            state.refresh(ctx, id.as_deref(), files);
            state
        }
        None => SearchState::build(ctx, id.as_deref(), files)?,
    };
    Ok(cached.insert(state).results(query, options, include_trashed))
}

/// The `paths` of a rescan: files below `pages/`, relative to the notecraft folder.
fn rescan_paths(params: &Map<String, Value>) -> Result<Option<Vec<String>>, CmdError> {
    let Some(list) = params.get("paths").and_then(Value::as_array) else { return Ok(None) };
    list.iter()
        .map(|v| {
            let text = v.as_str().unwrap_or_default();
            if RelPath::parse(text).is_ok() && is_page_path(text) {
                Ok(text.to_owned())
            } else {
                Err(CmdError::invalid(Some("paths"), "paths: each must be a Markdown file below pages/"))
            }
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

/// `workspace.rescan`: reads the files again and reports what differs from what this session had
/// read or written. It writes nothing; the undo steps of a reloaded file are dropped.
pub(crate) fn rescan(session: &mut Session, params: &Map<String, Value>) -> CmdResult {
    let wanted = rescan_paths(params)?;
    let files = session.files().ok_or_else(no_workspace)?;
    let id = workspace_id(session);
    let old = session.search_state().borrow_mut().take();
    let seen = session.seen_pages();
    let port = Port(files);
    let now = match &wanted {
        None => SearchState::build(&port, id.as_deref(), files)?,
        Some(paths) => {
            let mut part = SearchState::default();
            for path in paths {
                part.load(&port, path, id.as_deref(), files.modified(path).unwrap_or(0));
            }
            part
        }
    };
    // What the session knew of a file: what it last read or wrote, else what it indexed.
    let before = |path: &str| -> Option<Option<String>> {
        match seen.get(path) {
            Some(d) => Some(d.clone()),
            None => old.as_ref().map(|o| o.pages.get(path).map(|i| i.digest.clone())),
        }
    };
    let paths: BTreeSet<&str> = match &wanted {
        Some(paths) => paths.iter().map(String::as_str).collect(),
        None => now
            .pages
            .keys()
            .chain(old.iter().flat_map(|o| o.pages.keys()))
            .map(String::as_str)
            .chain(seen.keys().map(String::as_str).filter(|p| is_page_path(p)))
            .collect(),
    };
    let (mut changed, mut added, mut removed) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut reloaded: HashSet<String> = HashSet::new();
    for path in &paths {
        let Some(was) = before(path) else { continue };
        let is = now.pages.get(*path);
        if was.as_deref() == is.map(|i| i.digest.as_str()) {
            continue;
        }
        reloaded.insert((*path).to_owned());
        let known = old.as_ref().and_then(|o| o.pages.get(*path)).map(|i| i.id);
        match (was.is_some(), is) {
            (false, Some(i)) => added.insert(i.id),
            (true, Some(i)) => changed.insert(i.id),
            (_, None) => known.is_some_and(|id| removed.insert(id)),
        };
    }
    // A file renamed outside is one item that changed.
    let renamed: Vec<Id> = added.intersection(&removed).copied().collect();
    for id in renamed {
        added.remove(&id);
        removed.remove(&id);
        changed.insert(id);
    }
    let conflicts: BTreeSet<Id> = now.pages.values().filter(|i| i.conflicted).map(|i| i.id).collect();
    let next = match &wanted {
        None => Some(now),
        Some(paths) => old.map(|mut o| {
            o.dirty.extend(paths.iter().cloned());
            o
        }),
    };
    *session.search_state().borrow_mut() = next;
    session.reloaded(&reloaded);
    let ids = |set: BTreeSet<Id>| set.iter().map(|i| i.to_string()).collect::<Vec<_>>();
    Ok(json!({ "changed": ids(changed), "added": ids(added), "removed": ids(removed), "conflicts": ids(conflicts) }))
}
