//! The page tree as the files say it (file-format §2.0, §4; ADR 0014): a bounded scan of
//! `pages/` that reads the head of every Markdown file. Until the index of L1 exists, every page
//! command scans; the scan sees what the running command or batch has staged.

use std::collections::{HashMap, HashSet};

use notecraft_md::frontmatter::{self, MAX_BYTES, Meta};
use notecraft_model::Id;
use serde_json::{Value, json};

use crate::ctx::Ctx;
use crate::error::{CmdError, ErrorCode};
use crate::files::EntryKind;

/// The root of the page tree.
pub(crate) const ROOT: &str = "pages";
/// The scan stops below this depth.
const MAX_DEPTH: usize = 64;
/// The scan stops after this many entries.
const MAX_ENTRIES: usize = 1_000_000;
/// The file that makes a folder a database (L2): its folder is not scanned as pages.
const DATABASE_FILE: &str = "database.md";

/// A page found on disk.
#[derive(Debug, Clone)]
pub(crate) struct Page {
    pub id: Id,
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
        self.path.strip_suffix(".md").unwrap_or(&self.path)
    }

    pub fn is_trashed(&self) -> bool {
        self.meta.trashed.is_some()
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

/// The id of a page head: `None` when the file is not a page we manage.
fn read_page(ctx: &Ctx<'_>, path: &str) -> Option<(Id, Meta)> {
    let bytes = ctx.peek(path, MAX_BYTES + 8).ok()??;
    let text = String::from_utf8_lossy(&bytes);
    let meta = frontmatter::read_meta(&text).ok()?;
    let id = Id::parse(meta.id.as_deref()?).ok()?;
    Some((id, meta))
}

/// Scans `pages/`. A file without front matter or without a valid `id` is not a page (adoption
/// of such files is US-L1-17), a file that cannot be read is skipped, and a folder with a
/// `database.md` is left alone (databases are L2).
pub(crate) fn scan(ctx: &Ctx<'_>) -> Result<Tree, CmdError> {
    let mut pages: Vec<Page> = Vec::new();
    let mut tokens = HashSet::new();
    let mut stack = vec![(ROOT.to_string(), 0usize)];
    let mut seen = 0usize;
    while let Some((folder, depth)) = stack.pop() {
        let entries = ctx.list(&folder)?;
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
                EntryKind::Dir if depth < MAX_DEPTH => stack.push((path, depth + 1)),
                EntryKind::Dir => return Err(limit()),
                EntryKind::File => {
                    let Some(stem) = e.name.strip_suffix(".md") else { continue };
                    tokens.insert(stem.rsplit('-').next().unwrap_or(stem).to_ascii_lowercase());
                    if let Some((id, meta)) = read_page(ctx, &path) {
                        pages.push(Page { id, path, meta, parent: None });
                    }
                }
                EntryKind::Other => {}
            }
        }
    }
    pages.sort_by(|a, b| a.path.cmp(&b.path));
    let by_path: HashMap<String, usize> = pages.iter().enumerate().map(|(i, p)| (p.path.clone(), i)).collect();
    for i in 0..pages.len() {
        let parent = pages.get(i).and_then(|p| by_path.get(&format!("{}.md", p.folder())).copied());
        if let Some(p) = pages.get_mut(i) {
            p.parent = parent;
        }
    }
    Ok(Tree { pages, tokens })
}

fn not_found(id: Id, field: Option<&str>) -> CmdError {
    let e = CmdError::new(ErrorCode::NotFound, format!("no page {id}")).with_detail("id", id.to_string());
    match field {
        Some(f) => e.with_detail("field", f),
        None => e,
    }
}

impl Tree {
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
}

/// `conflict`: two files carry one id (file-format §11).
pub(crate) fn duplicate(id: Id, pages: &[&Page]) -> CmdError {
    let paths: Vec<Value> = pages.iter().take(20).map(|p| json!(p.path)).collect();
    CmdError::new(ErrorCode::Conflict, format!("{} files carry the id {id}; nothing was changed", pages.len()))
        .with_detail("reason", "duplicate_id")
        .with_detail("id", id.to_string())
        .with_detail("paths", Value::Array(paths))
}
