//! The session's side of search (US-L1-10): what the `search` crate's index holds and how it
//! follows the files.
//!
//! The index is in memory. It is built on a thread of its own when a workspace opens, if the
//! session was asked to (`Session::index_in_background`, the app), else by the first search. A
//! commit marks the files it touches; the next search reads them again, so a search is never stale
//! after one's own change. Files changed outside are marked by `Session::mark_search_stale`, the
//! hook of the reload (`workspace.rescan`, US-L1-17).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use notecraft_md::frontmatter;
use notecraft_md::links::text_links;
use notecraft_model::Id;
use notecraft_search::{Doc, Index, Options, Query, plain_line};
use serde_json::{Value, json};

use crate::ctx::{Ctx, no_workspace};
use crate::error::{CmdError, ErrorCode};
use crate::files::{DirEntry, DiskFiles, Files};
use crate::linkpath::{self, Named, Resolver};
use crate::pages::{ROOT, Source, scan_source, strip_md};
use crate::session::Session;

/// The most bytes of a page that are indexed (the page file limit, file-format §10).
use crate::commands::PAGE_FILE_MAX as FILE_MAX;
/// How far up a breadcrumb or a trash check walks.
const DEPTH_MAX: usize = 64;

struct Info {
    id: Id,
    title: String,
    trashed: bool,
    adopted: bool,
    links: Vec<Out>,
    /// The graph does not hold all its links: the file is too large, or holds too many.
    unchecked: bool,
}

/// One link of a page to a file of the workspace.
pub(crate) struct Out {
    /// The path the link names (a stale one included).
    pub(crate) target: String,
    /// The destination as it is written.
    pub(crate) dest: String,
    /// The link's words, cut at [`SNIPPET_MAX`] characters and then ending in `…`.
    pub(crate) words: String,
    /// Where the link begins, a byte of the page's body.
    pub(crate) at: usize,
    /// The line it is in, as a reader sees it; only for the first link to each target.
    snippet: String,
}

/// The most links of one page the graph holds.
const LINKS_MAX: usize = 100_000;
/// A longer line, in bytes, gives the words of the link alone as its snippet.
const LINE_MAX: usize = 8 << 10;
/// How many characters of a line a snippet shows before the link, and in all.
const SNIPPET_BEFORE: usize = 60;
const SNIPPET_MAX: usize = 200;

/// The lines of a body as a reader sees them, the last one read kept: many links can share a line.
struct Lines<'a> {
    body: &'a str,
    start: usize,
    end: usize,
    plain: Option<String>,
}

impl Lines<'_> {
    /// What a reader sees around the link at byte `at`, whose words are `words`. The line is made
    /// plain whole before it is cut, so no Markdown is ever cut in two and shown.
    fn snippet(&mut self, at: usize, words: &str) -> String {
        if self.plain.is_none() || at < self.start || at > self.end {
            self.start = self.body.get(..at).and_then(|b| b.rfind('\n')).map_or(0, |i| i + 1);
            self.end = self.body.get(at..).and_then(|a| a.find('\n')).map_or(self.body.len(), |i| at + i);
            let line = self.body.get(self.start..self.end).unwrap_or("");
            self.plain = Some(if line.len() <= LINE_MAX { plain_line(line) } else { String::new() });
        }
        let plain = self.plain.as_deref().unwrap_or("");
        if plain.is_empty() {
            return words.chars().take(SNIPPET_MAX).collect();
        }
        let found = if words.is_empty() { 0 } else { plain.find(words).unwrap_or(0) };
        let before = plain.get(..found).map_or(0, |p| p.chars().count());
        let skip = before.saturating_sub(SNIPPET_BEFORE);
        let mut rest = plain.chars().skip(skip);
        let mut out: String = if skip > 0 { "…".to_owned() } else { String::new() };
        out.extend(rest.by_ref().take(SNIPPET_MAX));
        if rest.next().is_some() {
            out.push('…');
        }
        out
    }
}

/// The links of the page at `path` to files of the workspace, in the order they are written;
/// `None` when it holds more than the graph does.
/// The body starts at byte `from` of `text`; the whole file is read, so that two rules at the head of
/// the body are not taken for front matter.
fn outgoing(path: &str, text: &str, from: usize) -> Option<Vec<Out>> {
    let body = text.get(from..)?;
    let folder = linkpath::folder_of(path);
    let mut seen = HashSet::new();
    let mut lines = Lines { body, start: 0, end: 0, plain: None };
    let links = text_links(text, LINKS_MAX).ok()?;
    Some(
        links
            .into_iter()
            .filter_map(|link| {
                let named = linkpath::join(folder, &linkpath::parse(&link.dest)?.path)?;
                let words = link.text.as_deref().unwrap_or("");
                let snippet = if seen.insert(named.clone()) { lines.snippet(link.at.saturating_sub(from), words) } else { String::new() };
                let mut said: String = link.label.chars().take(SNIPPET_MAX).collect();
                if link.label.chars().nth(SNIPPET_MAX).is_some() {
                    said.push('…');
                }
                Some(Out { snippet, words: said, at: link.at.saturating_sub(from), dest: link.dest, target: named })
            })
            .collect(),
    )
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
        let Ok(Some(mut bytes)) = src.head(path, FILE_MAX + 1) else { return };
        let cut = bytes.len() > FILE_MAX;
        bytes.truncate(FILE_MAX);
        let head = Bytes(&bytes);
        let Some(page) = crate::pages::read_page(&head, path, workspace_id) else { return };
        let (id, meta, adopted) = page;
        let text = String::from_utf8_lossy(&bytes);
        let (_, body) = frontmatter::split_front_matter(&text);
        let title = meta.title.clone().unwrap_or_default();
        self.index.upsert(path, Doc { title: &title, body, modified });
        let links = outgoing(path, &text, text.len() - body.len());
        let info = Info {
            unchecked: cut || links.is_none(),
            id,
            title,
            trashed: meta.trashed.as_deref().is_some_and(frontmatter::is_trashed_value),
            adopted: adopted.is_some(),
            links: links.unwrap_or_default(),
        };
        self.pages.insert(path.to_owned(), info);
        if let Some(dir) = strip_md(path) {
            self.by_dir.insert(dir.to_owned(), path.to_owned());
        }
    }

    /// Indexes every page `src` lists. A set `cancel` stops it between two pages, with an error
    /// nobody reads: the build was dropped.
    fn build(src: &dyn Source, workspace_id: Option<&str>, files: &dyn Files, cancel: Option<&AtomicBool>) -> Result<SearchState, CmdError> {
        let stopped = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        let cancelled = || CmdError::new(ErrorCode::Io, "the index build was cancelled").with_detail("reason", "cancelled");
        if stopped() {
            return Err(cancelled());
        }
        let mut state = SearchState::default();
        for page in scan_source(src, workspace_id)?.pages {
            if stopped() {
                return Err(cancelled());
            }
            state.load(src, &page.path, workspace_id, files.modified(&page.path).unwrap_or(0));
        }
        Ok(state)
    }

    fn refresh(&mut self, src: &dyn Source, workspace_id: Option<&str>, files: &dyn Files) {
        for path in std::mem::take(&mut self.dirty) {
            self.load(src, &path, workspace_id, files.modified(&path).unwrap_or(0));
        }
    }

    /// The indexed pages as links name them.
    pub(crate) fn resolver(&self) -> Resolver<'_, &str> {
        let mut resolver = Resolver::new();
        for (path, info) in &self.pages {
            resolver.add(path, info.id, info.adopted, path.as_str());
        }
        resolver
    }

    /// The ids of the indexed pages.
    pub(crate) fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.pages.values().map(|i| i.id)
    }

    /// The pages with a link that leads to one of `targets`, as (path, snippet of the first such
    /// link), in no order. A link of a page to itself is left out.
    pub(crate) fn linking_to(&self, targets: &HashSet<&str>) -> Vec<(&str, &str)> {
        let resolver = self.resolver();
        self.pages
            .iter()
            .filter(|(path, _)| !targets.contains(path.as_str()))
            .filter_map(|(path, info)| {
                let link = info.links.iter().filter(|l| strip_md(&l.target).is_some()).find(|l| match resolver.find(&l.target) {
                    Named::Item(found) => targets.contains(found),
                    // A folder without its page has no file, and is linked to by the path it would have.
                    Named::Unknown => targets.contains(l.target.as_str()),
                    Named::Ambiguous => false,
                })?;
                Some((path.as_str(), link.snippet.as_str()))
            })
            .collect()
    }

    /// The indexed pages in path order, each with its links to files of the workspace.
    pub(crate) fn pages_with_links(&self) -> Vec<(&str, Id, &[Out])> {
        let mut out: Vec<(&str, Id, &[Out])> = self.pages.iter().map(|(p, i)| (p.as_str(), i.id, i.links.as_slice())).collect();
        out.sort_unstable_by_key(|(path, ..)| *path);
        out
    }

    /// The pages whose links the graph does not all hold.
    pub(crate) fn unchecked(&self) -> impl Iterator<Item = &str> {
        self.pages.iter().filter(|(_, i)| i.unchecked).map(|(p, _)| p.as_str())
    }

    /// The paths of the files that carry `id`.
    pub(crate) fn paths_of(&self, id: Id) -> HashSet<&str> {
        self.pages.iter().filter(|(_, i)| i.id == id).map(|(p, _)| p.as_str()).collect()
    }

    /// The id and title of the page at `path`, and whether it is in the trash.
    pub(crate) fn page(&self, path: &str) -> Option<(Id, &str, bool)> {
        self.pages.get(path).map(|i| (i.id, i.title.as_str(), self.hidden(path)))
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
    /// Held for its drop only: dropping the build (workspace closed, switched or reopened) sets
    /// the flag, so that the thread stops instead of finishing an index nobody will take.
    _cancel: CancelOnDrop,
}

/// Sets its flag when dropped.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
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
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let spawned =
            std::thread::Builder::new().name("notecraft-index".to_owned()).spawn(move || SearchState::build(&files, Some(&id), &files, Some(&stop)));
        match spawned {
            Ok(thread) => self.building = Some(Building { thread, dirty: BTreeSet::new(), _cancel: CancelOnDrop(cancel) }),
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

/// Gives the session's index, built or brought up to date first, to `read`. A build in the
/// background is waited for.
pub(crate) fn with_state<R>(ctx: &Ctx<'_>, read: impl FnOnce(&SearchState) -> R) -> Result<R, CmdError> {
    let session = ctx.session();
    let files = session.files().ok_or_else(no_workspace)?;
    let id = workspace_id(session);
    // Inside a batch the earlier commands have only staged their changes: they are read for this
    // call, and stay marked, so that they are read again whether the batch commits or not.
    let staged: Vec<String> = session.pending_changes().into_iter().map(|(path, _)| path).filter(|p| is_page_path(p)).collect();
    let mut cache = session.search_cache().borrow_mut();
    cache.finish(true);
    let mut state = match cache.state.take() {
        Some(mut state) => {
            state.dirty.extend(staged.iter().cloned());
            state.refresh(ctx, id.as_deref(), files);
            state
        }
        None => SearchState::build(ctx, id.as_deref(), files, None)?,
    };
    let result = read(&state);
    state.dirty.extend(staged);
    cache.state = Some(state);
    Ok(result)
}

/// The results of `search.query`.
pub(crate) fn query(ctx: &Ctx<'_>, query: &Query, options: Options, include_trashed: bool) -> Result<Vec<Value>, CmdError> {
    with_state(ctx, |state| state.results(query, options, include_trashed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{DirEntry, EntryKind, FileError};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A source of `n` pages that counts how many it was asked to read.
    struct Many {
        n: usize,
        reads: std::cell::Cell<usize>,
    }

    impl Source for Many {
        fn entries(&self, folder: &str) -> Result<Vec<DirEntry>, CmdError> {
            Ok(if folder == ROOT { (0..self.n).map(|i| DirEntry { name: format!("p{i}.md"), kind: EntryKind::File }).collect() } else { Vec::new() })
        }
        fn head(&self, _path: &str, _max: usize) -> Result<Option<Vec<u8>>, CmdError> {
            self.reads.set(self.reads.get() + 1);
            Ok(Some(b"hello\n".to_vec()))
        }
    }

    struct NoFiles;

    impl Files for NoFiles {
        fn read(&self, _path: &str) -> Result<Option<Vec<u8>>, FileError> {
            Ok(None)
        }
        fn write(&mut self, _path: &str, _bytes: &[u8]) -> Result<(), FileError> {
            Ok(())
        }
        fn remove(&mut self, _path: &str) -> Result<(), FileError> {
            Ok(())
        }
    }

    #[test]
    fn a_cancelled_build_stops_reading_pages() {
        let src = Many { n: 50, reads: std::cell::Cell::new(0) };
        let cancel = AtomicBool::new(true);
        assert!(SearchState::build(&src, None, &NoFiles, Some(&cancel)).is_err());
        assert!(src.reads.get() < src.n, "a cancelled build must not read every page");
        cancel.store(false, Ordering::Relaxed);
        let before = src.reads.get();
        assert!(SearchState::build(&src, None, &NoFiles, Some(&cancel)).is_ok());
        assert!(src.reads.get() - before >= src.n, "an uncancelled build reads every page");
    }

    #[test]
    fn dropping_a_build_asks_its_thread_to_stop() {
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn(|| Ok(SearchState::default()));
        drop(Building { thread, dirty: BTreeSet::new(), _cancel: CancelOnDrop(cancel.clone()) });
        assert!(cancel.load(Ordering::Relaxed));
    }
}
