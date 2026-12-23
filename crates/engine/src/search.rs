//! The session's side of search (US-L1-10): what the `search` crate's index holds and how it
//! follows the files.
//!
//! The index is in memory. It is built on a thread of its own when a workspace opens, if the
//! session was asked to (`Session::index_in_background`, the app), else by the first search. A
//! commit marks the files it touches; the next search reads them again, so a search is never stale
//! after one's own change. Files changed outside are marked by `Session::mark_search_stale`, the
//! hook of the reload (`workspace.rescan`, US-L1-17).

use std::collections::{BTreeSet, HashMap};
use std::thread::JoinHandle;

use notecraft_md::frontmatter;
use notecraft_model::Id;
use notecraft_search::{Doc, Index, Options, Query};
use serde_json::{Value, json};

use crate::ctx::{Ctx, no_workspace};
use crate::error::CmdError;
use crate::files::{DirEntry, DiskFiles, Files};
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
        let info = Info { id, title, trashed: meta.trashed.as_deref().is_some_and(frontmatter::is_trashed_value) };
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

/// Where the session's index stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStatus {
    /// There is none; the next search builds it.
    Absent,
    /// Being built on its own thread.
    Building,
    Ready,
    /// The background build failed; the next search builds it and reports why it cannot.
    Failed,
}

/// The index being built on its own thread.
struct Building {
    thread: JoinHandle<Result<SearchState, CmdError>>,
    /// Files changed since the build began.
    dirty: BTreeSet<String>,
}

/// The session's index, built or being built.
#[derive(Default)]
pub(crate) struct SearchCache {
    state: Option<SearchState>,
    building: Option<Building>,
    failed: bool,
}

impl SearchCache {
    /// Marks a file that changed, or is about to.
    pub(crate) fn touch(&mut self, path: &str) {
        if !is_page_path(path) {
            return;
        }
        if let Some(s) = &mut self.state {
            s.dirty.insert(path.to_owned());
        }
        if let Some(b) = &mut self.building {
            b.dirty.insert(path.to_owned());
        }
    }

    pub(crate) fn status(&self) -> IndexStatus {
        match (&self.state, &self.building, self.failed) {
            (Some(_), _, _) => IndexStatus::Ready,
            (None, Some(_), _) => IndexStatus::Building,
            (None, None, true) => IndexStatus::Failed,
            (None, None, false) => IndexStatus::Absent,
        }
    }

    /// Starts to build the index of `workspace` on a thread of its own, unless there is one, one is
    /// being built or a build failed. Where there are no threads it is `Failed`.
    pub(crate) fn start(&mut self, workspace: &notecraft_store::Workspace) {
        if self.status() != IndexStatus::Absent {
            return;
        }
        let files = DiskFiles(workspace.clone());
        let id = workspace.manifest().id_text.clone();
        let spawned = std::thread::Builder::new().name("notecraft-index".to_owned()).spawn(move || SearchState::build(&files, Some(&id), &files));
        match spawned {
            Ok(thread) => self.building = Some(Building { thread, dirty: BTreeSet::new() }),
            Err(_) => self.failed = true,
        }
    }

    /// Takes in a finished build, waiting for it when `wait`; whether one ended.
    pub(crate) fn finish(&mut self, wait: bool) -> bool {
        let Some(building) = self.building.take_if(|b| wait || b.thread.is_finished()) else { return false };
        match building.thread.join() {
            Ok(Ok(mut state)) => {
                state.dirty.extend(building.dirty);
                self.state = Some(state);
            }
            _ => self.failed = true,
        }
        true
    }
}

fn workspace_id(session: &Session) -> Option<String> {
    session.workspace().map(|w| w.manifest().id_text.clone())
}

/// The results of `search.query`, building or refreshing the session's index first. A build in the
/// background is waited for.
pub(crate) fn query(ctx: &Ctx<'_>, query: &Query, options: Options, include_trashed: bool) -> Result<Vec<Value>, CmdError> {
    let session = ctx.session();
    let files = session.files().ok_or_else(no_workspace)?;
    let id = workspace_id(session);
    // Inside a batch the earlier commands have only staged their changes: they are read for this
    // search, and stay marked, so that they are read again whether the batch commits or not.
    let staged: Vec<String> = session.pending_changes().into_iter().map(|(path, _)| path).filter(|p| is_page_path(p)).collect();
    let mut cache = session.search_cache().borrow_mut();
    cache.finish(true);
    let mut state = match cache.state.take() {
        Some(mut state) => {
            state.dirty.extend(staged.iter().cloned());
            state.refresh(ctx, id.as_deref(), files);
            state
        }
        None => SearchState::build(ctx, id.as_deref(), files)?,
    };
    let results = state.results(query, options, include_trashed);
    state.dirty.extend(staged);
    cache.state = Some(state);
    Ok(results)
}
