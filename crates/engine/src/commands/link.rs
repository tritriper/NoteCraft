//! Page links (US-L1-09): `link.backlinks`, `link.list`, the mentions `page.rename` updates, and what the links
//! of a page point at. All read the link graph, which is part of the session's search index and
//! lives and follows the files as it does: a page is read again only when it changed.

use std::collections::{HashMap, HashSet};

use notecraft_md::links::{TextLink, retitle_links};
use notecraft_model::Id;
use serde_json::{Map, Value, json};

use super::block::blocks_at;
use super::page::{TITLE_MAX, read_text, required_id, unreadable};
use super::tree::{FILE_MAX, LINKS_MAX, OPS_MAX, Pages, conflicted, resolver};
use crate::adopted::adopted_id;
use crate::blocks::ANSWER_IDS_MAX;
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::files::EntryKind;
use crate::linkpath::{self, Named};
use crate::pages::{Adopted, IdRef, Page, ROOT, Tree, scan, strip_md};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::search::{SearchState, with_state};
use crate::session::Session;

static BACKLINKS_FIELDS: [Field; 1] = [Field { name: "page", kind: Kind::Id, required: true, description: "the page linked to" }];

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

/// The paths of the files a parameter names, when the index knows exactly one id for it.
fn indexed(state: &SearchState, r: &IdRef) -> Option<HashSet<String>> {
    let id = match r {
        IdRef::Full(id) => *id,
        IdRef::Short(short) => {
            let mut found = state.ids().filter(|id| id.ends_with_short(short));
            let one = found.next()?;
            if found.any(|other| other != one) {
                return None;
            }
            one
        }
    };
    let paths: HashSet<String> = state.paths_of(id).into_iter().map(str::to_string).collect();
    (!paths.is_empty()).then_some(paths)
}

/// The files of the page `r` names: from the index, else from a scan of the tree (a folder that
/// has no page file of its own, or a parameter to refuse).
fn files_of(ctx: &Ctx<'_>, r: &IdRef) -> Result<HashSet<String>, CmdError> {
    if let Some(found) = with_state(ctx, |state| indexed(state, r))? {
        return Ok(found);
    }
    let tree = scan(ctx)?;
    let id = tree.resolve(r, "page")?;
    let paths: HashSet<String> = tree.find(id).iter().map(|p| p.path.clone()).collect();
    if paths.is_empty() {
        return Err(CmdError::new(ErrorCode::NotFound, format!("no page {id}")).with_detail("field", "page").with_detail("id", id.to_string()));
    }
    Ok(paths)
}

fn backlinks(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let paths = files_of(ctx, &required_id(p, "page")?)?;
    let found = with_state(ctx, |state| {
        let targets: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let mut found: Vec<(String, String, Id, String)> = state
            .linking_to(&targets)
            .into_iter()
            .filter_map(|(path, snippet)| {
                let (id, title, trashed) = state.page(path)?;
                (!trashed).then(|| (title.to_string(), path.to_string(), id, snippet.to_string()))
            })
            .collect();
        found.sort();
        found
    })?;
    let list: Vec<Value> =
        found.into_iter().map(|(title, _, id, snippet)| json!({ "page": id.to_string(), "title": title, "snippet": snippet })).collect();
    Ok(json!({ "backlinks": list }))
}

/// Whether the link, written in a file of `folder`, leads to the file at `target`.
fn leads_to(link: &TextLink, folder: &str, target: &str, pages: &Pages<'_>) -> bool {
    let Some(named) = linkpath::parse(&link.dest).and_then(|d| linkpath::join(folder, &d.path)) else { return false };
    match pages.find(&named) {
        Named::Item(page) => page.path == target,
        Named::Unknown => named == target,
        Named::Ambiguous => false,
    }
}

/// What a rename did to the mentions of a page.
#[derive(Default)]
pub(super) struct Mentioned {
    /// The renamed page's own text with its mentions of itself updated, when it has some.
    pub own: Option<String>,
    /// The other pages rewritten.
    pub updated: Vec<String>,
    pub notices: Vec<Value>,
}

/// What the words of a mention say for a page without a title, so that the next title finds them.
const UNTITLED: &str = "Untitled";

fn not_checked(path: &str) -> Value {
    json!({
        "code": "mentions_not_updated",
        "message": "This page could not be read for mentions (not UTF-8 text, over 10 MiB or too many links): any mention in it still shows the old title",
        "path": path,
    })
}

fn not_updated(path: &str, count: usize) -> Value {
    json!({
        "code": "mentions_not_updated",
        "message": "Some mentions in this page are written in a form that cannot be rewritten safely and still show the old title",
        "path": path,
        "count": count,
    })
}

/// Stages the new title in the words of every mention of `page` (file-format §4.6: a link whose
/// words are the old title). Only the pages the link graph names are read. A conflicted page that
/// would have to be written fails the whole command.
pub(super) fn retitle_mentions(ctx: &mut Ctx<'_>, tree: &Tree, page: &Page, text: &str, title: &str) -> Result<Mentioned, CmdError> {
    let mut out = Mentioned::default();
    // A link without words cannot be seen or followed: a page without a title is mentioned as
    // "Untitled".
    let named = |t: &str| if t.trim().is_empty() { UNTITLED.to_owned() } else { t.to_owned() };
    // The title as the file has it, whole: the one in the tree is cut at the limit.
    let whole = notecraft_md::frontmatter::read_meta(text).ok().and_then(|m| m.title);
    let (old, title) = (named(whole.as_deref().or(page.meta.title.as_deref()).unwrap_or("")), named(title));
    let (old, title) = (old.as_str(), title.as_str());
    if old == title {
        return Ok(out);
    }
    // A mention made in the app holds the title as it is shown, cut at the limit.
    let shown: String = old.chars().take(TITLE_MAX).collect();
    let pages = resolver(tree);
    let retitle = |text: &str, folder: &str, path: &str| {
        let is_old = |words: &str| words == old || words == shown;
        retitle_links(text, LINKS_MAX, title, &mut |link| link.text.as_deref().is_some_and(is_old) && leads_to(link, folder, &page.path, &pages))
            .map_err(|_| {
                CmdError::new(ErrorCode::Io, format!("{path} holds too many links to rename safely; nothing was changed"))
                    .with_detail("reason", "link_limit")
                    .with_detail("path", path)
            })
    };
    let own = retitle(text, page.folder(), &page.path)?;
    if own.skipped > 0 {
        out.notices.push(not_updated(&page.path, own.skipped));
    }
    out.own = own.text;

    let (mut sources, mut unchecked): (Vec<String>, Vec<String>) = with_state(ctx, |state| {
        let targets = HashSet::from([page.path.as_str()]);
        (
            state.linking_to(&targets).into_iter().map(|(path, _)| path.to_string()).collect(),
            state.unchecked().filter(|p| *p != page.path).map(str::to_string).collect(),
        )
    })?;
    unchecked.sort();
    sources.retain(|s| !unchecked.contains(s));
    sources.sort();
    out.notices.extend(unchecked.iter().map(|p| not_checked(p)));
    let by_path: HashMap<&str, &Page> = tree.pages.iter().map(|p| (p.path.as_str(), p)).collect();
    for source in sources {
        let Some(q) = by_path.get(source.as_str()).copied().filter(|q| q.adopted != Some(Adopted::Folder)) else { continue };
        let Some(head) = ctx.peek(&q.path, FILE_MAX + 1)? else { continue };
        let Some(head) = String::from_utf8(head).ok().filter(|h| h.len() <= FILE_MAX) else {
            out.notices.push(not_checked(&q.path));
            continue;
        };
        let found = retitle(&head, q.folder(), &q.path)?;
        if found.skipped > 0 {
            out.notices.push(not_updated(&q.path, found.skipped));
        }
        if found.text.is_none() {
            continue;
        }
        let (current, _) = read_text(ctx, q).map_err(|e| if e.code == ErrorCode::Conflict { conflicted(&q.path) } else { e })?;
        if matches!(q.adopted, Some(Adopted::Unreadable(_))) {
            return Err(unreadable(q));
        }
        if let Some(changed) = retitle(&current, q.folder(), &q.path)?.text {
            if out.updated.len() + 1 >= OPS_MAX {
                return Err(CmdError::new(ErrorCode::Io, "too many files for one transaction").with_detail("reason", "too_many_files"));
            }
            ctx.write(&q.path, changed.as_bytes());
            out.updated.push(q.id.to_string());
        }
    }
    Ok(out)
}

/// What a link of a page points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// Not a link to a Markdown file of the workspace: a web address, an attachment, a heading.
    Other,
    Page {
        id: String,
        title: String,
        trashed: bool,
    },
    /// A Markdown file that is there and is not a page (a database, for one).
    File,
    /// Nothing is there: a broken link (file-format §4.6).
    Broken,
    /// Two files or more claim it: which page it leads to cannot be told.
    Ambiguous,
}

/// The folders listed so far, so that many links into one folder list it once.
#[derive(Default)]
struct Listed(HashMap<String, HashMap<String, EntryKind>>);

impl Listed {
    /// The entries of `folder`; none when it cannot be listed.
    fn of(&mut self, ctx: &Ctx<'_>, folder: &str) -> &HashMap<String, EntryKind> {
        let read = || ctx.list(folder).unwrap_or_default().into_iter().map(|e| (e.name, e.kind)).collect();
        self.0.entry(folder.to_string()).or_insert_with(read)
    }

    /// What is at exactly `path`, each name compared as a folder lists it: a file system that
    /// ignores case must not make a link resolve here that another computer would find broken.
    fn exact(&mut self, ctx: &Ctx<'_>, path: &str) -> Option<EntryKind> {
        let mut folder = String::new();
        let mut kind = None;
        for name in path.split('/') {
            if kind == Some(EntryKind::File) {
                return None;
            }
            kind = Some(*self.of(ctx, &folder).get(name)?);
            if !folder.is_empty() {
                folder.push('/');
            }
            folder.push_str(name);
        }
        kind
    }
}

/// What the link that names the workspace path `named` leads to: the one rule, for the window
/// and `link.list`.
fn target_of(ctx: &Ctx<'_>, state: &SearchState, pages: &linkpath::Resolver<'_, &str>, listed: &mut Listed, named: &str) -> LinkTarget {
    if strip_md(named).is_none() {
        return if listed.exact(ctx, named).is_some() { LinkTarget::File } else { LinkTarget::Broken };
    }
    match pages.find(named) {
        Named::Item(path) => match state.page(path) {
            Some((id, title, trashed)) => LinkTarget::Page { id: id.to_string(), title: title.to_string(), trashed },
            None => LinkTarget::Broken,
        },
        Named::Ambiguous => LinkTarget::Ambiguous,
        Named::Unknown => unindexed(ctx, listed, named),
    }
}

/// The target of a link that names no indexed page.
fn unindexed(ctx: &Ctx<'_>, listed: &mut Listed, named: &str) -> LinkTarget {
    if listed.exact(ctx, named) == Some(EntryKind::File) {
        return LinkTarget::File;
    }
    // A folder that holds pages and has no file is a page (file-format §2.0).
    let folder = strip_md(named).unwrap_or(named);
    let rel = folder.strip_prefix(ROOT).and_then(|r| r.strip_prefix('/'));
    if let Some(rel) = rel
        && listed.exact(ctx, folder) == Some(EntryKind::Dir)
        && listed.of(ctx, folder).iter().any(|(name, kind)| *kind == EntryKind::Dir || strip_md(name).is_some())
        && let Some(ws) = ctx.session().workspace()
    {
        let id = adopted_id(&ws.manifest().id_text, &format!("{rel}.md"));
        let title = folder.rsplit('/').next().unwrap_or(folder).to_string();
        return LinkTarget::Page { id: id.to_string(), title, trashed: false };
    }
    LinkTarget::Broken
}

impl Session {
    /// What each of `dests`, link destinations written in the page `page`, points at, in order.
    /// Reads only what changed since the last call, and writes nothing. Waits for an index being
    /// built: an app asks once `index_status` is `Ready`.
    pub fn link_targets(&self, page: &str, dests: &[&str]) -> Result<Vec<LinkTarget>, CmdError> {
        let ctx = Ctx::new(self, crate::Actor::app());
        let r = IdRef::parse(page).ok_or_else(|| CmdError::invalid(Some("page"), "page: not an id"))?;
        let from = files_of(&ctx, &r)?.into_iter().min().unwrap_or_default();
        let folder = linkpath::folder_of(&from);
        let named: Vec<Option<String>> = dests.iter().map(|dest| linkpath::parse(dest).and_then(|d| linkpath::join(folder, &d.path))).collect();
        with_state(&ctx, |state| {
            let (pages, mut listed) = (state.resolver(), Listed::default());
            let target = |name: &Option<String>| match name {
                Some(name) => target_of(&ctx, state, &pages, &mut listed, name),
                None => LinkTarget::Other,
            };
            named.iter().map(target).collect()
        })
    }
}

/// How many links `link.list` gives at once, and at most.
const LIST_DEFAULT: u64 = 100;
const LIST_MAX: i64 = 1_000;
/// The longest cursor: a path of the workspace in hexadecimal, with room around it.
const CURSOR_MAX: usize = 32 << 10;
/// The most pages named as not listed.
const UNLISTED_MAX: usize = 20;
const STATES: [&str; 4] = ["ok", "broken", "trashed", "ambiguous"];

static LIST_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: false, description: "the links written in this page; absent: in the whole workspace" },
    Field { name: "state", kind: Kind::Enum(&STATES), required: false, description: "only the links in this state" },
    Field { name: "limit", kind: Kind::Integer { min: 1, max: LIST_MAX }, required: false, description: "links, default 100" },
    Field { name: "cursor", kind: Kind::String { max_len: CURSOR_MAX }, required: false, description: "the cursor of the answer before" },
];

/// One link of the answer.
struct Row {
    path: String,
    page: String,
    at: usize,
    text: String,
    target: String,
    state: &'static str,
}

/// Where the last answer stopped, and what it was asked: opaque to a caller (hexadecimal).
struct Cursor {
    page: Option<String>,
    state: Option<String>,
    path: String,
    at: usize,
}

impl Cursor {
    fn write(&self) -> String {
        let value = json!([self.page, self.state, self.path, self.at]).to_string();
        value.bytes().map(|b| format!("{b:02x}")).collect()
    }

    fn read(text: &str) -> Option<Cursor> {
        let digits = text.as_bytes();
        if !digits.len().is_multiple_of(2) {
            return None;
        }
        let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
        let value: Value = serde_json::from_slice(&digits.chunks(2).map(byte).collect::<Option<Vec<u8>>>()?).ok()?;
        let [page, state, path, at] = value.as_array()?.as_slice() else { return None };
        let own = |v: &Value| v.as_str().map(str::to_string);
        Some(Cursor { page: own(page), state: own(state), path: own(path)?, at: usize::try_from(at.as_u64()?).ok()? })
    }
}

fn list(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let wanted = p.get("state").and_then(Value::as_str);
    let limit = usize::try_from(p.get("limit").and_then(Value::as_u64).unwrap_or(LIST_DEFAULT)).unwrap_or_default();
    let page = p.get("page").and_then(Value::as_str);
    let after = match p.get("cursor").and_then(Value::as_str) {
        Some(text) => Some(
            Cursor::read(text)
                .filter(|c| c.page.as_deref() == page && c.state.as_deref() == wanted)
                .ok_or_else(|| CmdError::invalid(Some("cursor"), "cursor: not one that this question was answered with"))?,
        ),
        None => None,
    };
    let only = match page {
        Some(_) => Some(files_of(ctx, &required_id(p, "page")?)?),
        None => None,
    };
    let (rows, unlisted) = with_state(ctx, |state| {
        let (pages, mut listed) = (state.resolver(), Listed::default());
        // A page in the trash is listed when it is asked for, not with the workspace.
        let in_scope = |path: &str| match &only {
            Some(paths) => paths.contains(path),
            None => state.page(path).is_some_and(|(.., trashed)| !trashed),
        };
        let mut rows = Vec::new();
        for (path, id, links) in state.pages_with_links() {
            if !in_scope(path) {
                continue;
            }
            for link in links {
                let (state_name, target) = match target_of(ctx, state, &pages, &mut listed, &link.target) {
                    LinkTarget::Page { id, trashed, .. } => (if trashed { "trashed" } else { "ok" }, id),
                    LinkTarget::File => ("ok", link.dest.clone()),
                    LinkTarget::Broken => ("broken", link.dest.clone()),
                    LinkTarget::Ambiguous => ("ambiguous", link.dest.clone()),
                    LinkTarget::Other => continue,
                };
                if wanted.is_none_or(|w| w == state_name) {
                    let (path, page) = (path.to_string(), id.to_string());
                    rows.push(Row { path, page, at: link.at, text: link.words.clone(), target, state: state_name });
                }
            }
        }
        let mut unlisted: Vec<String> = state.unchecked().filter(|p| in_scope(p)).map(str::to_string).collect();
        unlisted.sort();
        (rows, unlisted)
    })?;
    let total = rows.len();
    let from = after.map_or(0, |c| rows.partition_point(|r| (r.path.as_str(), r.at) <= (c.path.as_str(), c.at)));
    let part = rows.get(from..from.saturating_add(limit).min(total)).unwrap_or(&[]);
    let mut links = Vec::with_capacity(part.len());
    let mut ids = 0;
    for (n, run) in part.chunk_by(|a, b| a.path == b.path).enumerate() {
        let Some(first) = run.first() else { continue };
        // Pages of very many blocks: the rest comes with the cursor.
        if ids >= ANSWER_IDS_MAX {
            break;
        }
        let offsets: Vec<usize> = run.iter().map(|r| r.at).collect();
        let (blocks, count) = blocks_at(ctx, &first.path, &offsets, n + 1)?;
        ids += count;
        for (row, block) in run.iter().zip(blocks) {
            links.push(json!({ "page": row.page, "block": block, "text": row.text, "target": row.target, "state": row.state }));
        }
    }
    let part = part.get(..links.len()).unwrap_or(part);
    let mut out = json!({ "links": links, "total": total });
    if let Some(o) = out.as_object_mut() {
        if let Some(last) = part.last().filter(|_| from + part.len() < total) {
            let cursor = Cursor { page: page.map(str::to_string), state: wanted.map(str::to_string), path: last.path.clone(), at: last.at };
            o.insert("cursor".to_string(), json!(cursor.write()));
        }
        if !unlisted.is_empty() {
            let message = "The links of this page are not all listed: the file is over 10 MiB or holds too many links";
            let notices: Vec<Value> =
                unlisted.iter().take(UNLISTED_MAX).map(|path| json!({ "code": "links_not_listed", "message": message, "path": path })).collect();
            let mut notices = notices;
            if unlisted.len() > UNLISTED_MAX {
                let (message, count) = ("More pages have links that are not all listed than are named", unlisted.len() - UNLISTED_MAX);
                notices.push(json!({ "code": "notices_truncated", "message": message, "count": count }));
            }
            o.insert("notices".to_string(), json!(notices));
        }
    }
    Ok(out)
}

pub(crate) fn specs() -> [CommandSpec; 2] {
    [
        CommandSpec {
            id: "link.list",
            label: "List links",
            location: "Page › Links",
            shortcut: None,
            params: ParamsSchema(&LIST_FIELDS),
            mutates: false,
            enabled,
            run: Handler::Apply(list),
        },
        CommandSpec {
            id: "link.backlinks",
            label: "Show backlinks",
            location: "Page › Linked from",
            shortcut: None,
            params: ParamsSchema(&BACKLINKS_FIELDS),
            mutates: false,
            enabled,
            run: Handler::Apply(backlinks),
        },
    ]
}
