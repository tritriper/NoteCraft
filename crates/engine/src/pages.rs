//! The page tree as the files say it (file-format §2.0, §4; ADR 0014): a bounded scan of
//! `pages/` that reads the head of every Markdown file. Until the index of L1 exists, every page
//! command scans; the scan sees what the running command or batch has staged.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use notecraft_md::frontmatter::{self, FenceState, MAX_BYTES, Meta, Value as Yaml};
use notecraft_model::{Id, order};
use notecraft_store::{PathError, RelPath};
use serde_json::{Value, json};

use crate::adopted::adopted_id;
use crate::commands::TITLE_MAX;
use crate::ctx::Ctx;
use crate::error::{CmdError, ErrorCode};
use crate::files::{DirEntry, DiskFiles, EntryKind, Files};

/// The root of the page tree.
pub(crate) const ROOT: &str = "pages";
/// The scan stops below this depth.
const MAX_DEPTH: usize = 64;
/// The scan stops after this many entries.
const MAX_ENTRIES: usize = 1_000_000;
/// The reason of a page whose front matter cannot be used because it is conflicted.
pub(crate) const CONFLICTED: &str = "conflicted";
/// The file that makes a folder a database (L2): its folder is not scanned as pages.
const DATABASE_FILE: &str = "database.md";

/// The name without its `.md` extension, the extension matched in any ASCII case (file-format
/// §9.2): `None` for any other name.
pub(crate) fn strip_md(name: &str) -> Option<&str> {
    let at = name.len().checked_sub(3)?;
    let (stem, ext) = (name.get(..at)?, name.get(at..)?);
    ext.eq_ignore_ascii_case(".md").then_some(stem)
}

/// A name or path as a file system that ignores case may compare it: two that fold alike can be
/// one file. Lower, upper, lower covers what full case folding makes of `ß` and `ẞ` (`ss`), `ſ`
/// (`s`) and ligatures such as `ﬁ`; `to_lowercase` alone does not.
pub(crate) fn case_folded(name: &str) -> String {
    name.to_lowercase().to_uppercase().to_lowercase()
}

/// A path the store refuses to open for the names in it (a colon, a Windows device name, a
/// trailing dot): foreign folders and files can carry one.
pub(crate) fn unnameable(path: &str) -> bool {
    RelPath::parse(path).is_err_and(|e| e != PathError::TooLong)
}

/// Why a page is an adopted file: a Markdown file NoteCraft did not write (ADR 0015).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Adopted {
    /// No front matter at all: the id is derived and the title is the file stem.
    NoFrontMatter,
    /// A readable front matter without a usable `id`: the id is derived, the keys are kept.
    NoId,
    /// A front matter that cannot be used, kept as it is and never rewritten (file-format §4.0):
    /// the reason is `oversized` (over 64 KiB or 1,000 keys) or `unreadable` (not YAML, or an `id`
    /// that is not a valid id).
    Unreadable(&'static str),
    /// A folder that holds pages and has no `.md` next to it: an untitled page named after the
    /// folder (file-format §2.0). No file exists until a command first writes it.
    Folder,
}

/// A page found on disk.
#[derive(Debug, Clone)]
pub(crate) struct Page {
    pub id: Id,
    /// Set when the file has no `id` of its own yet; the first write adds it.
    pub adopted: Option<Adopted>,
    /// Workspace-relative path of the file.
    pub path: String,
    pub meta: Meta,
    /// Index of the page whose folder this file sits in, when there is one.
    pub parent: Option<usize>,
}

impl Page {
    /// The folder of the file.
    pub fn folder(&self) -> &str {
        self.path.rsplit_once('/').map_or(ROOT, |(f, _)| f)
    }

    /// The folder of this page's children: the path without `.md`.
    pub fn children_dir(&self) -> &str {
        strip_md(&self.path).unwrap_or(&self.path)
    }

    /// In the trash: `trashed` has a value other than `false`, `null`, `~` or empty (file-format §4.1).
    pub fn is_trashed(&self) -> bool {
        self.meta.trashed.as_deref().is_some_and(frontmatter::is_trashed_value)
    }

    /// Why the front matter cannot be used, when it cannot.
    pub fn unreadable(&self) -> Option<&'static str> {
        match self.adopted {
            Some(Adopted::Unreadable(reason)) => Some(reason),
            _ => None,
        }
    }

    /// The page's order key when it is usable (a key that is not counts as absent, G2-65).
    pub fn key(&self) -> Option<&str> {
        self.meta.order.as_deref().filter(|k| order::is_usable(k))
    }
}

/// The order siblings are shown in (file-format §4.1, §4.3): keyed pages by key (code point),
/// equal keys by id; pages without a usable key after them, by title and then id. The path settles
/// two files that carry one id.
pub(crate) fn display_order(a: &Page, b: &Page) -> Ordering {
    let by_id = a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path));
    match (a.key(), b.key()) {
        (Some(x), Some(y)) => x.cmp(y).then(by_id),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.meta.title.as_deref().unwrap_or("").cmp(b.meta.title.as_deref().unwrap_or("")).then(by_id),
    }
}

pub(crate) struct Tree {
    pub pages: Vec<Page>,
    /// The last dash-separated part of every file name seen, lower case: the short ids in use.
    pub tokens: HashSet<String>,
}

fn limit() -> CmdError {
    CmdError::new(ErrorCode::Io, "the page tree is too large to scan").with_detail("reason", "scan_limit")
}

/// What a scan reads: the entries of a folder and the head of a file.
pub(crate) trait Source {
    fn entries(&self, folder: &str) -> Result<Vec<DirEntry>, CmdError>;
    fn head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, CmdError>;
}

impl Source for Ctx<'_> {
    fn entries(&self, folder: &str) -> Result<Vec<DirEntry>, CmdError> {
        self.list(folder)
    }

    fn head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, CmdError> {
        self.peek(path, max)
    }
}

impl Source for DiskFiles {
    fn entries(&self, folder: &str) -> Result<Vec<DirEntry>, CmdError> {
        Ok(self.list(folder)?)
    }

    fn head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, CmdError> {
        Ok(self.read_head(path, max)?)
    }
}

/// The page a file is: its own id when it has one, else the id derived from the workspace and
/// the path (file-format §2.1). `None` when the file cannot be read, or is adopted in a session
/// that has no workspace id.
pub(crate) fn read_page(src: &dyn Source, path: &str, workspace_id: Option<&str>) -> Option<(Id, Meta, Option<Adopted>)> {
    let bytes = src.head(path, MAX_BYTES + 8).ok()??;
    identify(&bytes, path, workspace_id)
}

/// The ids the two sides of a conflicted file give it, without repeats (file-format §11).
pub(crate) fn conflict_ids(text: &str) -> Vec<Id> {
    let (ours, theirs) = frontmatter::conflict_sides(text);
    let id = |side: &str| frontmatter::read_meta(side).ok()?.id.and_then(|s| Id::parse(&s).ok());
    let mut ids: Vec<Id> = [id(&ours), id(&theirs)].into_iter().flatten().collect();
    ids.dedup();
    ids
}

/// [`read_page`] of bytes already read. A conflicted file keeps its id when both sides give the
/// same one; when they do not, it goes by the derived id until it is resolved.
pub(crate) fn identify(bytes: &[u8], path: &str, workspace_id: Option<&str>) -> Option<(Id, Meta, Option<Adopted>)> {
    let mut found = identify_whole(bytes, path, workspace_id)?;
    // A title over the limit is shown cut; the file keeps it (file-format §10).
    if let Some(title) = found.1.title.as_mut()
        && let Some((at, _)) = title.char_indices().nth(TITLE_MAX)
    {
        title.truncate(at);
    }
    Some(found)
}

fn identify_whole(bytes: &[u8], path: &str, workspace_id: Option<&str>) -> Option<(Id, Meta, Option<Adopted>)> {
    let text = String::from_utf8_lossy(bytes);
    let stem = path.rsplit('/').next().and_then(strip_md).unwrap_or_default();
    let derived = || {
        let rel = path.strip_prefix(ROOT).and_then(|r| r.strip_prefix('/')).unwrap_or(path);
        workspace_id.map(|w| adopted_id(w, rel))
    };
    let by_stem = |mut meta: Meta| {
        if meta.title.is_none() {
            meta.title = Some(stem.to_string());
        }
        meta
    };
    if frontmatter::has_conflict_markers(&text) {
        let (ours, theirs) = frontmatter::conflict_sides(&text);
        let read = |side: &str| frontmatter::read_meta(side).ok();
        let (a, b) = (read(&ours), read(&theirs));
        let id = |m: &Option<Meta>| m.as_ref().and_then(|m| m.id.as_deref()).and_then(|s| Id::parse(s).ok());
        let (ia, ib) = (id(&a), id(&b));
        if ia.is_some() || ib.is_some() {
            let meta = by_stem(a.or(b).unwrap_or_default());
            return match ia {
                Some(one) if ia == ib => Some((one, meta, None)),
                _ => Some((derived()?, meta, Some(Adopted::Unreadable(CONFLICTED)))),
            };
        }
    }
    match frontmatter::fence_state(&text) {
        FenceState::Absent => Some((derived()?, by_stem(Meta::default()), Some(Adopted::NoFrontMatter))),
        _ if let Some(why) = front_matter_problem(&text) => Some((derived()?, by_stem(Meta::default()), Some(Adopted::Unreadable(why)))),
        _ => {
            let meta = frontmatter::read_meta(&text).ok()?;
            match own_id(&text) {
                Some(Some(id)) => Some((id, meta, None)),
                _ => Some((derived()?, by_stem(meta), Some(Adopted::NoId))),
            }
        }
    }
}

/// The `id` line of a front matter: `None` without one, `Some(None)` when it is not a valid id.
fn own_id(text: &str) -> Option<Option<Id>> {
    let entries = frontmatter::read_entries(text).ok()?;
    let value = &entries.iter().find(|e| e.key == "id")?.value;
    Some(match value {
        Yaml::Scalar(s) => Id::parse(s).ok(),
        _ => None,
    })
}

/// Why the front matter of a page's file cannot be used, when it cannot (file-format §4.0):
/// `oversized`, or `unreadable` (not YAML, or an `id` that is not a valid id, which is never
/// replaced). Such a front matter is never rewritten.
pub fn front_matter_problem(text: &str) -> Option<&'static str> {
    match frontmatter::fence_state(text) {
        FenceState::Absent => None,
        FenceState::TooLarge => Some("oversized"),
        FenceState::Unreadable => Some("unreadable"),
        FenceState::Closed => matches!(own_id(text), Some(None)).then_some("unreadable"),
    }
}

/// Scans `pages/`. A Markdown file without an id of its own is an adopted page (ADR 0015): its
/// id is derived and nothing is written. A file that cannot be read is skipped, and a folder with
/// a `database.md` is left alone (databases are L2).
pub(crate) fn scan(ctx: &Ctx<'_>) -> Result<Tree, CmdError> {
    let workspace_id = ctx.session().workspace().map(|w| w.manifest().id_text.clone());
    let tree = scan_source(ctx, workspace_id.as_deref())?;
    ctx.note_scanned(&tree);
    Ok(tree)
}

pub(crate) fn scan_source(src: &dyn Source, workspace_id: Option<&str>) -> Result<Tree, CmdError> {
    let mut pages: Vec<Page> = Vec::new();
    let mut tokens = HashSet::new();
    let mut stack = vec![(ROOT.to_string(), 0usize)];
    let mut seen = 0usize;
    // The child folders that have a `.md` file beside them, readable or not.
    let mut named: HashSet<String> = HashSet::new();
    while let Some((folder, depth)) = stack.pop() {
        let entries = src.entries(&folder)?;
        seen += entries.len();
        if seen > MAX_ENTRIES {
            return Err(limit());
        }
        if entries.iter().any(|e| e.kind == EntryKind::File && e.name == DATABASE_FILE) {
            continue;
        }
        for e in entries {
            if e.name.starts_with('.') {
                continue;
            }
            let path = format!("{folder}/{}", e.name);
            match e.kind {
                // Left alone rather than failing the whole tree (docs/gaps.md).
                EntryKind::Dir if unnameable(&path) => {}
                EntryKind::Dir if depth < MAX_DEPTH => stack.push((path, depth + 1)),
                EntryKind::Dir => return Err(limit()),
                EntryKind::File => {
                    let Some(stem) = strip_md(&e.name) else { continue };
                    let found = read_page(src, &path, workspace_id);
                    named.insert(strip_md(&path).unwrap_or(&path).to_string());
                    // An adopted file's name has no short id: it reserves none.
                    if found.as_ref().is_none_or(|(_, _, adopted)| adopted.is_none()) {
                        tokens.insert(stem.rsplit('-').next().unwrap_or(stem).to_ascii_lowercase());
                    }
                    if let Some((id, meta, adopted)) = found {
                        pages.push(Page { id, adopted, path, meta, parent: None });
                    }
                }
                EntryKind::Other => {}
            }
        }
    }
    if let Some(workspace_id) = workspace_id {
        let nodes = folder_nodes(&pages, named, workspace_id);
        pages.extend(nodes);
    }
    pages.sort_by(|a, b| a.path.cmp(&b.path));
    // The page whose child folder a file sits in: the first (by path) of the files that name it.
    let mut by_dir: HashMap<String, usize> = HashMap::new();
    for (i, p) in pages.iter().enumerate() {
        by_dir.entry(p.children_dir().to_string()).or_insert(i);
    }
    for i in 0..pages.len() {
        let parent = pages.get(i).and_then(|p| by_dir.get(p.folder()).copied());
        if let Some(p) = pages.get_mut(i) {
            p.parent = parent;
        }
    }
    Ok(Tree { pages, tokens })
}

/// The pages for the folders that hold pages and have no `.md` of their own. A node's id is the
/// one its file `<folder>.md` would be adopted with, so clones agree on it; when a file elsewhere
/// already carries that id (the node's file was moved by hand), the folder path with a trailing
/// `/` is used instead.
fn folder_nodes(pages: &[Page], mut named: HashSet<String>, workspace_id: &str) -> Vec<Page> {
    let taken: HashSet<Id> = pages.iter().map(|p| p.id).collect();
    let mut nodes = Vec::new();
    for page in pages {
        let mut folder = page.folder();
        while folder != ROOT && named.insert(folder.to_string()) {
            let rel = folder.strip_prefix(ROOT).and_then(|r| r.strip_prefix('/')).unwrap_or(folder);
            let mut id = adopted_id(workspace_id, &format!("{rel}.md"));
            if taken.contains(&id) {
                id = adopted_id(workspace_id, &format!("{rel}/"));
            }
            let (parent, name) = folder.rsplit_once('/').unwrap_or((ROOT, folder));
            let meta = Meta { title: Some(name.to_string()), ..Meta::default() };
            nodes.push(Page { id, adopted: Some(Adopted::Folder), path: format!("{folder}.md"), meta, parent: None });
            folder = parent;
        }
    }
    nodes
}

fn not_found(id: Id, field: Option<&str>) -> CmdError {
    let e = CmdError::new(ErrorCode::NotFound, format!("no page {id}")).with_detail("id", id.to_string());
    match field {
        Some(f) => e.with_detail("field", f),
        None => e,
    }
}

/// The most candidates an ambiguous short id lists.
const CANDIDATES_MAX: usize = 100;

/// An id parameter as given: a whole id, or a short id of 8 to 25 characters that the page tree
/// resolves (commands.md §1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IdRef {
    Full(Id),
    /// Lower case.
    Short(String),
}

impl IdRef {
    /// `None` when the text is neither an id nor a short id.
    pub fn parse(text: &str) -> Option<IdRef> {
        if text.len() == Id::LEN {
            return Id::parse(text).ok().map(IdRef::Full);
        }
        notecraft_model::is_short_id_text(text).then(|| IdRef::Short(text.to_ascii_lowercase()))
    }
}

impl Tree {
    /// The id a parameter names: a whole id as it is (whether a page has it is the caller's
    /// question), a short id by the pages whose id ends with it. `not_found` when none does,
    /// `invalid_params` with `details.candidates` (full ids) when several do.
    pub fn resolve(&self, r: &IdRef, field: &str) -> Result<Id, CmdError> {
        let short = match r {
            IdRef::Full(id) => return Ok(*id),
            IdRef::Short(s) => s,
        };
        let mut found: Vec<Id> = self.pages.iter().map(|p| p.id).filter(|id| id.ends_with_short(short)).collect();
        found.sort();
        found.dedup();
        match found.as_slice() {
            [one] => Ok(*one),
            [] => Err(CmdError::new(ErrorCode::NotFound, format!("no page has an id ending in {short}"))
                .with_detail("field", field)
                .with_detail("id", short.as_str())),
            many => {
                let candidates: Vec<Value> = many.iter().take(CANDIDATES_MAX).map(|id| json!(id.to_string())).collect();
                Err(CmdError::invalid(Some(field), format!("{field}: {} pages have an id ending in {short}; give more of it", many.len()))
                    .with_detail("candidates", Value::Array(candidates)))
            }
        }
    }

    /// Every file that carries `id`.
    pub fn find(&self, id: Id) -> Vec<&Page> {
        self.pages.iter().filter(|p| p.id == id).collect()
    }

    /// The one page with `id`: `not_found` when none, `conflict` when two files carry the id.
    pub fn one(&self, id: Id, field: Option<&str>) -> Result<&Page, CmdError> {
        let found = self.find(id);
        match found.as_slice() {
            [] => Err(not_found(id, field)),
            [page] => Ok(page),
            many => Err(duplicate(id, many)),
        }
    }

    /// The ancestors of a page, nearest first.
    pub fn ancestors(&self, page: &Page) -> Vec<&Page> {
        let mut out = Vec::new();
        let mut at = page.parent;
        while let Some(i) = at {
            let Some(p) = self.pages.get(i) else { break };
            out.push(p);
            if out.len() > MAX_DEPTH {
                break;
            }
            at = p.parent;
        }
        out
    }

    /// Whether the page or an ancestor is in the trash: the page is hidden.
    pub fn is_hidden(&self, page: &Page) -> bool {
        page.is_trashed() || self.ancestors(page).iter().any(|a| a.is_trashed())
    }

    /// The one live page with `id`: `not_found` when none or hidden by the trash.
    pub fn live(&self, id: Id, field: Option<&str>) -> Result<&Page, CmdError> {
        let page = self.one(id, field)?;
        if self.is_hidden(page) { Err(not_found(id, field)) } else { Ok(page) }
    }

    /// The pages below `page`, by folder.
    pub fn descendants(&self, page: &Page) -> Vec<&Page> {
        let prefix = format!("{}/", page.children_dir());
        self.pages.iter().filter(|p| p.path.starts_with(&prefix)).collect()
    }

    /// The pages whose file sits in `folder`.
    pub fn in_folder(&self, folder: &str) -> Vec<&Page> {
        self.pages.iter().filter(|p| p.folder() == folder).collect()
    }

    /// The pages of `folder` in the order they are shown.
    pub fn shown_in(&self, folder: &str) -> Vec<&Page> {
        let mut pages = self.in_folder(folder);
        pages.sort_by(|a, b| display_order(a, b));
        pages
    }

    /// Every folder that holds pages, with its pages in the order they are shown.
    pub fn by_folder(&self) -> HashMap<&str, Vec<&Page>> {
        let mut map: HashMap<&str, Vec<&Page>> = HashMap::new();
        for p in &self.pages {
            map.entry(p.folder()).or_default().push(p);
        }
        for pages in map.values_mut() {
            pages.sort_by(|a, b| display_order(a, b));
        }
        map
    }
}

/// `conflict`: two files carry one id (file-format §11).
pub(crate) fn duplicate(id: Id, pages: &[&Page]) -> CmdError {
    let paths: Vec<Value> = pages.iter().take(20).map(|p| json!(p.path)).collect();
    CmdError::new(ErrorCode::Conflict, format!("{} files carry the id {id}; nothing was changed", pages.len()))
        .with_detail("reason", "duplicate_id")
        .with_detail("id", id.to_string())
        .with_detail("paths", Value::Array(paths))
}
