//! `page.list`, `page.move` (commands.md §3, US-L1-02, ADR 0016) and `page.renameFile`
//! (US-L1-30), which shares the move's relocation and link rewrite. All read the page tree
//! the way the other page commands do (a bounded scan, ADR 0014); `page.move` stages the whole
//! move, the order keys and the link rewrites, and the session commits them as one transaction and
//! one undo step.

use std::collections::{HashMap, HashSet};

use notecraft_md::frontmatter;
use notecraft_md::links::{Destination, destinations, rewrite_link_destinations};
use notecraft_model::{Id, order, short_id, slug};
use notecraft_store::JOURNAL_MAX_OPS;
use serde_json::{Map, Value, json};

use super::page::{
    barred, depth_check, file_bytes, folded_names, folders_of_file, id_param, invalid, keyed_text, read_text, required_id, resolved, rev_of,
    stage_rewrites, unreadable, unsupported_order,
};
use crate::ctx::Ctx;
use crate::emoji;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::files::EntryKind;
use crate::linkpath::{self, Dest};
use crate::mentions::Mentions;
use crate::pages::{Adopted, Page, ROOT, Tree, case_folded, scan, strip_md};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// The most pages one `page.list` returns.
const LIST_MAX_ITEMS: usize = 100_000;
/// The most links one page may hold for a move to look at (the rewrite refuses beyond).
const LINKS_MAX: usize = 100_000;
/// The largest file a move reads or rewrites (file-format §10: the page file limit).
pub(super) const FILE_MAX: usize = 10 << 20;
/// The most bytes one move reads.
pub(super) const MOVE_BYTES_MAX: usize = 64 << 20;
/// The most operations one move stages: a write and a removal per moved file, a write per
/// rewritten file.
pub(super) const OPS_MAX: usize = JOURNAL_MAX_OPS - 1;
/// The folders below a page that a move follows.
const DEPTH_MAX: usize = 64;
/// The most notices one move reports.
const NOTICES_MAX: usize = 200;
const DATABASE_FILE: &str = "database.md";

static LIST_FIELDS: [Field; 3] = [
    Field { name: "parent", kind: Kind::Id, required: false, description: "the page whose children to list; absent: the root pages" },
    Field {
        name: "depth",
        kind: Kind::Integer { min: 1, max: 64 },
        required: false,
        description: "levels to list (default 1); deeper levels nest as `children`",
    },
    Field { name: "includeTrashed", kind: Kind::Bool, required: false, description: "also list pages in the trash" },
];
static MOVE_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page to move, with its subtree" },
    Field {
        name: "parent",
        kind: Kind::IdOrNull,
        required: false,
        description: "the new parent; null: the root; absent: the same parent (a reorder)",
    },
    Field { name: "after", kind: Kind::Id, required: false, description: "a sibling under the new parent to place it after" },
    Field { name: "before", kind: Kind::Id, required: false, description: "a sibling under the new parent to place it before" },
];

static RENAME_FILE_FIELDS: [Field; 2] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page whose file takes the slug of its title, with its child folder" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

fn too_many() -> CmdError {
    CmdError::new(ErrorCode::Io, "too many files for one transaction").with_detail("reason", "too_many_files")
}

fn too_large(path: &str) -> CmdError {
    CmdError::new(ErrorCode::Io, format!("{path} is too large to move")).with_detail("reason", "too_large").with_detail("path", path)
}

// ---- page.list ----

struct Lister<'a> {
    by_folder: HashMap<&'a str, Vec<&'a Page>>,
    include_trashed: bool,
    count: usize,
}

impl<'a> Lister<'a> {
    fn visible(&self, folder: &str) -> Vec<&'a Page> {
        self.by_folder.get(folder).map(|v| v.iter().copied().filter(|p| self.include_trashed || !p.is_trashed()).collect()).unwrap_or_default()
    }

    /// The items of `folder`, `levels` deep.
    fn items(&mut self, folder: &str, levels: usize) -> Result<Vec<Value>, CmdError> {
        let mut out = Vec::new();
        for page in self.visible(folder) {
            self.count += 1;
            if self.count > LIST_MAX_ITEMS {
                return Err(
                    CmdError::new(ErrorCode::Io, "too many pages to list at once; list a part of the tree").with_detail("reason", "too_many_items")
                );
            }
            let has_children = !self.visible(page.children_dir()).is_empty();
            let mut item = json!({
                "id": page.id.to_string(),
                "kind": "page",
                "title": page.meta.title.as_deref().unwrap_or(""),
                "hasChildren": has_children,
                "trashed": page.is_trashed(),
            });
            // Only a value that stands for one emoji is offered to show; a hand-written other one
            // stays in the file and `page.get`.
            if let Some(icon) = page.meta.icon.as_deref().and_then(emoji::as_icon)
                && let Some(o) = item.as_object_mut()
            {
                o.insert("icon".to_string(), json!(icon));
            }
            if levels > 1 && has_children {
                let children = self.items(page.children_dir(), levels - 1)?;
                if let Some(o) = item.as_object_mut() {
                    o.insert("children".to_string(), Value::Array(children));
                }
            }
            out.push(item);
        }
        Ok(out)
    }
}

fn list(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let parent_ref = id_param(p, "parent")?;
    let levels = p.get("depth").and_then(Value::as_u64).map_or(1, |d| usize::try_from(d).unwrap_or(1)).clamp(1, DEPTH_MAX);
    let include_trashed = p.get("includeTrashed").and_then(Value::as_bool).unwrap_or(false);
    let tree = scan(ctx)?;
    let parent = resolved(&tree, parent_ref.as_ref(), "parent")?;
    let folder = match parent {
        Some(id) => {
            let page = if include_trashed { tree.one(id, Some("parent"))? } else { tree.live(id, Some("parent"))? };
            page.children_dir().to_string()
        }
        None => ROOT.to_string(),
    };
    let mut lister = Lister { by_folder: tree.by_folder(), include_trashed, count: 0 };
    let items = lister.items(&folder, levels)?;
    Ok(json!({ "items": items }))
}

// ---- page.move ----

/// How the moved subtree's paths change.
pub(super) struct Plan {
    old_page: String,
    new_page: String,
    old_dir: String,
    new_dir: String,
}

impl Plan {
    /// Nothing moves.
    fn still() -> Plan {
        // A workspace path never starts with `/`, so no path is under the empty folder.
        Plan { old_page: String::new(), new_page: String::new(), old_dir: String::new(), new_dir: String::new() }
    }

    /// The new path of a file that moves, `None` for one that stays.
    fn map(&self, path: &str) -> Option<String> {
        if path == self.old_page {
            return Some(self.new_page.clone());
        }
        let rest = path.strip_prefix(&self.old_dir)?.strip_prefix('/')?;
        Some(format!("{}/{rest}", self.new_dir))
    }
}

/// What a link's path names (file-format §4.6): the page whose short id ends the file name, else
/// the page at that exact path.
enum Target<'a> {
    Page(&'a Page),
    /// Not a page: the path as written.
    Unknown(String),
    /// More than one page claims the short id and none is at the path: not touched.
    Ambiguous,
}

pub(super) struct Resolver<'a> {
    by_path: HashMap<&'a str, &'a Page>,
    by_token: HashMap<String, Vec<&'a Page>>,
}

impl<'a> Resolver<'a> {
    pub(super) fn new(tree: &'a Tree) -> Resolver<'a> {
        let mut by_path = HashMap::new();
        let mut by_token: HashMap<String, Vec<&Page>> = HashMap::new();
        for page in &tree.pages {
            by_path.insert(page.path.as_str(), page);
            // An adopted file's name has no short id (file-format §2.1): it resolves by path.
            if page.adopted.is_some() {
                continue;
            }
            let token = token_of(&page.path);
            if token.len() >= 8 && page.id.to_string().to_ascii_lowercase().ends_with(&token) {
                by_token.entry(token).or_default().push(page);
            }
        }
        Resolver { by_path, by_token }
    }

    fn find(&self, path: &str) -> Target<'a> {
        if strip_md(path).is_none() {
            return Target::Unknown(path.to_string());
        }
        if let Some(candidates) = self.by_token.get(&token_of(path)) {
            return match candidates.as_slice() {
                [one] => Target::Page(one),
                many => many.iter().find(|p| p.path == path).map_or(Target::Ambiguous, |p| Target::Page(p)),
            };
        }
        self.by_path.get(path).map_or_else(|| Target::Unknown(path.to_string()), |p| Target::Page(p))
    }
}

/// The last dash-separated part of a file name without `.md`, lower case.
fn token_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = strip_md(name).unwrap_or(name);
    stem.rsplit('-').next().unwrap_or(stem).to_ascii_lowercase()
}

/// The new destination for the link `raw` written in the file that sits at `from_old` now and at
/// `from_new` after the move; `None` when it stays as it is. A link changes when its file or its
/// target moves: it then names the target's new place, relative to the file's new place.
fn retarget(raw: &str, from_old: &str, from_new: &str, resolver: &Resolver<'_>, plan: &Plan) -> Option<String> {
    let Dest { path, encoded, fragment } = linkpath::parse(raw)?;
    let named = linkpath::join(linkpath::folder_of(from_old), &path)?;
    let target_old = match resolver.find(&named) {
        Target::Ambiguous => return None,
        Target::Page(page) => page.path.clone(),
        Target::Unknown(path) => path,
    };
    let target_new = plan.map(&target_old);
    if from_old == from_new && target_new.is_none() {
        return None;
    }
    let target_new = target_new.unwrap_or(target_old);
    // Still right where the file now is: leave the bytes alone.
    if linkpath::join(linkpath::folder_of(from_new), &path).as_deref() == Some(target_new.as_str()) {
        return None;
    }
    let relative = linkpath::relative(linkpath::folder_of(from_new), &target_new);
    Some(format!("{}{fragment}", linkpath::write(&relative, encoded)))
}

fn link_limit(path: &str) -> CmdError {
    CmdError::new(ErrorCode::Io, format!("{path} holds too many links to move safely; nothing was changed"))
        .with_detail("reason", "link_limit")
        .with_detail("path", path)
}

/// How many links of `text` (written in the file that sits at `from_old` now and at `from_new`
/// after the move) the rewrite leaves alone and the move breaks: links, images and definitions
/// that carry a query, or that the parser reads differently from their bytes, whose target moves
/// while the file does not, or the other way round. Autolinks and absolute URLs never need
/// rewriting.
fn unrewritten(ctx: &Ctx<'_>, text: &str, from_old: &str, from_new: &str, resolver: &Resolver<'_>, plan: &Plan) -> Result<usize, CmdError> {
    let found = destinations(text, LINKS_MAX).map_err(|_| link_limit(from_old))?;
    let file_moves = from_old != from_new;
    let mut count = 0usize;
    for d in found {
        if rewritable(&d, from_old) {
            continue;
        }
        let Some(path) = linkpath::plain_path(&d.dest) else { continue };
        let Some(named) = linkpath::join(linkpath::folder_of(from_old), &path) else { continue };
        let target = match resolver.find(&named) {
            Target::Ambiguous => continue,
            Target::Page(page) => page.path.clone(),
            Target::Unknown(path) => path,
        };
        // A target that is not a readable file (a folder, say) is no file of the workspace: not counted.
        let broken = if plan.map(&target).is_some() { !file_moves } else { file_moves && matches!(ctx.peek(&target, 1), Ok(Some(_))) };
        if broken {
            count += 1;
        }
    }
    Ok(count)
}

fn notice(path: &str, count: usize) -> Value {
    json!({
        "code": "links_not_rewritten",
        "message": "Some links in this page (links with a query, or written in a form that cannot be rewritten safely) were not updated and may no longer work",
        "path": path,
        "count": count,
    })
}

fn conflicted(path: &str) -> CmdError {
    CmdError::new(ErrorCode::Conflict, format!("{path} has conflict markers; a command that must rewrite its links is refused"))
        .with_detail("reason", "conflicted")
        .with_detail("path", path)
}

/// The text with its links rewritten for a file moving from `from_old` to `from_new`; `None` when
/// no link changes.
fn rewrite(text: &str, from_old: &str, from_new: &str, resolver: &Resolver<'_>, plan: &Plan) -> Result<Option<String>, CmdError> {
    rewrite_link_destinations(text, LINKS_MAX, &mut |raw| retarget(raw, from_old, from_new, resolver, plan)).map_err(|_| link_limit(from_old))
}

/// The text of a copy made at `to` of the file at `from`, whose links by path still reach what
/// they reached: nothing else moves. `None` when no link changes. The same rewrite as a move.
pub(super) fn rewrite_copy(text: &str, from: &str, to: &str, resolver: &Resolver<'_>) -> Result<Option<String>, CmdError> {
    rewrite(text, from, to, resolver, &Plan::still())
}

/// Whether the rewrite takes care of the destination `d` of a file at `from`.
pub(super) fn rewritable(d: &Destination, from: &str) -> bool {
    d.offered && linkpath::parse(&d.dest).and_then(|p| linkpath::join(linkpath::folder_of(from), &p.path)).is_some()
}

/// Every file below `dir`, any kind of file, in path order.
pub(super) fn files_below(ctx: &Ctx<'_>, dir: &str) -> Result<Vec<String>, CmdError> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_string(), 0usize)];
    while let Some((folder, depth)) = stack.pop() {
        for e in ctx.list(&folder)? {
            let path = format!("{folder}/{}", e.name);
            match e.kind {
                EntryKind::File => {
                    out.push(path);
                    if out.len() * 2 > OPS_MAX {
                        return Err(too_many());
                    }
                }
                // A folder whose name starts with `.` belongs to other tools: it stays (file-format §9.2).
                EntryKind::Dir if e.name.starts_with('.') => {}
                EntryKind::Dir if depth < DEPTH_MAX => stack.push((path, depth + 1)),
                EntryKind::Dir => return Err(CmdError::new(ErrorCode::Io, "the folder is nested too deeply").with_detail("reason", "scan_limit")),
                EntryKind::Other => {}
            }
        }
    }
    out.sort();
    Ok(out)
}

fn cycle(page: &Page, target: &Page) -> CmdError {
    CmdError::new(ErrorCode::WouldCreateCycle, format!("{} cannot move under {}: it is inside it", page.id, target.id))
        .with_detail("page", page.id.to_string())
        .with_detail("parent", target.id.to_string())
}

/// What the pages that stay need while a move looks at their links.
struct Stay<'a, 'b> {
    resolver: &'a Resolver<'a>,
    plan: &'a Plan,
    mentions: &'a Mentions,
    ops: usize,
    updated_links: &'b mut Vec<String>,
    notices: &'b mut Vec<Value>,
}

/// Rewrites the links of one page that stays, and notes the ones it cannot rewrite.
fn stay_page(ctx: &mut Ctx<'_>, q: &Page, st: &mut Stay<'_, '_>) -> Result<(), CmdError> {
    // A folder without its page has no file, and its path can name another file.
    if q.adopted == Some(Adopted::Folder) {
        return Ok(());
    }
    let Some(head) = ctx.peek(&q.path, FILE_MAX + 8)? else { return Ok(()) };
    if head.len() > FILE_MAX {
        return Ok(());
    }
    let Ok(head) = String::from_utf8(head) else { return Ok(()) };
    if !st.mentions.in_text(&head) {
        return Ok(());
    }
    let n = unrewritten(ctx, &head, &q.path, &q.path, st.resolver, st.plan)?;
    if n > 0 {
        st.notices.push(notice(&q.path, n));
    }
    if rewrite(&head, &q.path, &q.path, st.resolver, st.plan)?.is_none() {
        return Ok(());
    }
    let (text, _) = read_text(ctx, q).map_err(|e| if e.code == ErrorCode::Conflict { conflicted(&q.path) } else { e })?;
    if matches!(q.adopted, Some(Adopted::Unreadable(_))) {
        return Err(unreadable(q));
    }
    if let Some(changed) = rewrite(&text, &q.path, &q.path, st.resolver, st.plan)? {
        st.ops += 1;
        if st.ops > OPS_MAX {
            return Err(too_many());
        }
        ctx.write(&q.path, changed.as_bytes());
        st.updated_links.push(q.id.to_string());
    }
    Ok(())
}

fn page_move(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let page_ref = required_id(p, "page")?;
    let parent_given = p.contains_key("parent");
    let parent_ref = if p.get("parent").is_some_and(Value::is_null) { None } else { id_param(p, "parent")? };
    let (after_ref, before_ref) = (id_param(p, "after")?, id_param(p, "before")?);
    if after_ref.is_some() && before_ref.is_some() {
        return Err(invalid("before", "give `after` or `before`, not both"));
    }
    let tree = scan(ctx)?;
    let id = tree.resolve(&page_ref, "page")?;
    let (parent_id, after_id, before_id) = (
        resolved(&tree, parent_ref.as_ref(), "parent")?,
        resolved(&tree, after_ref.as_ref(), "after")?,
        resolved(&tree, before_ref.as_ref(), "before")?,
    );
    let page = tree.live(id, Some("page"))?;
    let target = parent_id.map(|pid| tree.live(pid, Some("parent"))).transpose()?;
    if let Some(t) = target
        && (t.path == page.path || t.path.starts_with(&format!("{}/", page.children_dir())))
    {
        return Err(cycle(page, t));
    }
    let target_dir = match (parent_given, target) {
        (_, Some(t)) => t.children_dir().to_string(),
        (true, None) => ROOT.to_string(),
        (false, None) => page.folder().to_string(),
    };
    if target_dir != page.folder() && ctx.list(&target_dir)?.iter().any(|e| e.kind == EntryKind::File && e.name == DATABASE_FILE) {
        return Err(invalid("parent", "a database is not a page: nothing can be moved into it here").with_detail("reason", "database"));
    }

    // Where it goes among its new siblings.
    // A folder node that can never be written takes no part: it could not get an order key.
    let names = folded_names(ctx, &target_dir)?;
    let (shown, unwritable): (Vec<&Page>, Vec<&Page>) =
        tree.shown_in(&target_dir).into_iter().partition(|s| s.path == page.path || barred(ctx, s, &names).is_none());
    let siblings: Vec<&Page> = shown.iter().copied().filter(|s| s.path != page.path).collect();
    let anchor = |anchor: Id, field: &str| -> Result<usize, CmdError> {
        let a = tree.live(anchor, Some(field))?;
        if a.path == page.path {
            return Err(invalid(field, "a page cannot be placed next to itself"));
        }
        if unwritable.iter().any(|s| s.path == a.path)
            && let Some(error) = barred(ctx, a, &names)
        {
            return Err(error);
        }
        siblings.iter().position(|s| s.path == a.path).ok_or_else(|| invalid(field, "not a child of the new parent"))
    };
    let at = match (after_id, before_id) {
        (Some(a), _) => anchor(a, "after")? + 1,
        (_, Some(b)) => anchor(b, "before")?,
        _ => siblings.len(),
    };
    let file_name = page.path.rsplit('/').next().unwrap_or(&page.path);
    let new_path = format!("{target_dir}/{file_name}");
    // Only compared when the page stays in its folder, which is then `target_dir`.
    let current = shown.iter().position(|s| s.path == page.path);
    if new_path == page.path && current == Some(at) {
        let bytes = file_bytes(ctx, page)?.unwrap_or_default();
        return Ok(json!({ "page": id.to_string(), "rev": rev_of(&bytes), "path": page.path, "updatedLinks": [], "updatedOrder": [] }));
    }
    let keys: Vec<Option<&str>> = siblings.iter().map(|s| s.key()).collect();
    let placed = order::place(&keys, at).ok_or_else(unsupported_order)?;

    // What moves: the file and everything in its child folder.
    let moving = new_path != page.path;
    let plan = Plan {
        old_page: page.path.clone(),
        new_page: new_path.clone(),
        old_dir: page.children_dir().to_string(),
        new_dir: strip_md(&new_path).unwrap_or(&new_path).to_string(),
    };
    let mut files = vec![page.path.clone()];
    if moving {
        if ctx.peek(&new_path, 1)?.is_some() || !ctx.list(&plan.new_dir)?.is_empty() {
            return Err(CmdError::new(ErrorCode::Conflict, format!("{new_path} exists; nothing was moved"))
                .with_detail("reason", "exists")
                .with_detail("path", new_path));
        }
        files.extend(files_below(ctx, &plan.old_dir)?);
    }
    if moving {
        // Every moved file counts, whatever its kind (file-format §10).
        let deepest = files.iter().filter_map(|f| plan.map(f)).map(|p| folders_of_file(&p)).max().unwrap_or(0);
        depth_check(deepest, "parent")?;
    }
    let mut ops = if moving { files.len() * 2 } else { 1 };
    if ops > OPS_MAX {
        return Err(too_many());
    }
    // The neighbours that get a key of their own are written too: counted before anything is read.
    ops += placed.rewrites.len();
    if ops > OPS_MAX {
        return Err(
            CmdError::new(ErrorCode::Io, "too many order keys to rewrite for one transaction").with_detail("reason", "too_many_order_rewrites")
        );
    }
    let moved = relocate(ctx, &tree, page, &plan, &files, Some(&placed.key), ops)?;

    // Neighbours that had to get a key of their own.
    let updated_order = stage_rewrites(ctx, &siblings, &placed.rewrites)?;
    let mut result =
        json!({ "page": id.to_string(), "rev": moved.rev, "path": new_path, "updatedLinks": moved.updated_links, "updatedOrder": updated_order });
    add_notices(&mut result, moved.notices);
    Ok(result)
}

struct Relocated {
    /// The new revision of the page.
    rev: String,
    updated_links: Vec<String>,
    notices: Vec<Value>,
}

/// Stages the files of `page` and its subtree at their places in `plan`, with every link into or
/// out of them rewritten. `order_key` is set on the page when given (a move); without it the page
/// keeps its front matter, except that an adopted file that changes path gets its `id`. `files`
/// is the page first, then what lies in its child folder when it moves; `ops` counts the staged
/// operations so far.
fn relocate(
    ctx: &mut Ctx<'_>,
    tree: &Tree,
    page: &Page,
    plan: &Plan,
    files: &[String],
    order_key: Option<&str>,
    ops: usize,
) -> Result<Relocated, CmdError> {
    let moving = plan.new_page != page.path;
    let resolver = Resolver::new(tree);
    let moved: HashSet<&str> = files.iter().map(String::as_str).collect();
    let mut mentions = Mentions::new();
    for f in files.iter().filter(|_| moving) {
        let token = token_of(f);
        let short_id = resolver.by_path.get(f.as_str()).is_some_and(|p| p.adopted.is_none()) && token.len() >= 8;
        mentions.add(f, short_id.then_some(token));
    }
    let mut notices: Vec<Value> = Vec::new();
    let mut updated_links: Vec<String> = Vec::new();
    let mut bytes_read = 0usize;
    let mut root_rev = String::new();

    for old in files {
        let new = if moving { plan.map(old).unwrap_or_else(|| old.clone()) } else { old.clone() };
        let known = resolver.by_path.get(old.as_str()).copied();
        let is_root = *old == page.path;
        // Per file: a page whose file ends in `.MD` can be renamed and keep its child folder, and a
        // file whose path stays must never be removed.
        let relocated = new != *old;
        if let (true, false, Some(q)) = (relocated, is_root, known)
            && q.unreadable().is_some()
        {
            // Its id follows its path, which changes: it cannot be rewritten, so it cannot move.
            return Err(unreadable(q));
        }
        let (text, bytes) = match (is_root, known) {
            (true, _) => read_text(ctx, page)?,
            _ => {
                if ctx.peek(old, FILE_MAX + 1)?.is_some_and(|h| h.len() > FILE_MAX) {
                    return Err(too_large(old));
                }
                let bytes =
                    ctx.read(old)?.ok_or_else(|| CmdError::new(ErrorCode::NotFound, format!("{old} vanished")).with_detail("path", old.as_str()))?;
                (String::from_utf8(bytes.clone()).unwrap_or_default(), bytes)
            }
        };
        if bytes.len() > FILE_MAX {
            return Err(too_large(old));
        }
        bytes_read += bytes.len();
        if bytes_read > MOVE_BYTES_MAX {
            return Err(too_large(old));
        }
        let mut out = bytes;
        let utf8 = std::str::from_utf8(&out).is_ok();
        if let (Some(q), true) = (known, utf8) {
            let mut text = text;
            let changed = if moving { rewrite(&text, old, &new, &resolver, plan)? } else { None };
            if moving {
                let n = unrewritten(ctx, &text, old, &new, &resolver, plan)?;
                if n > 0 {
                    notices.push(notice(&new, n));
                }
            }
            if let Some(changed) = changed {
                // A page that stays where it is and cannot be read is not rewritten either.
                if !is_root && q.unreadable().is_some() {
                    return Err(unreadable(q));
                }
                if frontmatter::has_conflict_markers(&text) {
                    return Err(conflicted(old));
                }
                updated_links.push(q.id.to_string());
                text = changed;
            }
            if let (true, Some(key)) = (is_root, order_key) {
                text = keyed_text(ctx, q, &text, "order", Some(&frontmatter::scalar(key)))?;
            } else if relocated && matches!(q.adopted, Some(Adopted::NoFrontMatter | Adopted::NoId | Adopted::Folder)) {
                // The derived id follows the path, which changes: the first write fixes it.
                text = keyed_text(ctx, q, &text, "id", Some(&q.id.to_string()))?;
            }
            out = text.into_bytes();
        } else if is_root {
            return Err(CmdError::new(ErrorCode::Corrupt, format!("{old} is not UTF-8 text"))
                .with_detail("reason", "utf8")
                .with_detail("path", old.as_str()));
        }
        if is_root {
            root_rev = rev_of(&out);
        }
        if relocated {
            ctx.write(&new, &out);
            ctx.remove(old);
        } else if known.is_some() {
            ctx.write(&new, &out);
        }
    }

    // Links in the pages that stay.
    let mut stay = Stay { resolver: &resolver, plan, mentions: &mentions, ops, updated_links: &mut updated_links, notices: &mut notices };
    for q in tree.pages.iter().filter(|q| moving && !moved.contains(q.path.as_str())) {
        stay_page(ctx, q, &mut stay)?;
    }

    updated_links.dedup();
    Ok(Relocated { rev: root_rev, updated_links, notices })
}

fn add_notices(result: &mut Value, mut notices: Vec<Value>) {
    if !notices.is_empty()
        && let Some(o) = result.as_object_mut()
    {
        if notices.len() > NOTICES_MAX {
            let dropped = notices.len() - NOTICES_MAX;
            notices.truncate(NOTICES_MAX);
            notices.push(
                json!({ "code": "notices_truncated", "message": "More pages have links that were not rewritten than are listed", "count": dropped }),
            );
        }
        o.insert("notices".to_string(), Value::Array(notices));
    }
}

// ---- page.renameFile ----

fn name_taken(path: &str) -> CmdError {
    invalid("page", &format!("{path} already exists; nothing was renamed")).with_detail("reason", "exists").with_detail("path", path)
}

/// Whether `folder` holds, under the name `new` in any letter case, something other than the
/// entry `old` that the rename would replace or merge with. An empty folder is no obstacle to a
/// folder.
fn taken(ctx: &Ctx<'_>, folder: &str, old: &str, new: &str, is_dir: bool) -> Result<bool, CmdError> {
    let want = case_folded(new);
    for e in ctx.list(folder)? {
        if e.name != old
            && case_folded(&e.name) == want
            && !(is_dir && e.kind == EntryKind::Dir && ctx.list(&format!("{folder}/{}", e.name))?.is_empty())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn rename_file(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let page_ref = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&page_ref, "page")?;
    let page = tree.live(id, Some("page"))?;
    let (_, bytes) = read_text(ctx, page)?;
    let current = rev_of(&bytes);
    if let Some(want) = p.get("expectedRev").and_then(Value::as_str)
        && want != current
    {
        return Err(CmdError::new(ErrorCode::Conflict, format!("{} changed since revision {want}", page.path))
            .with_detail("currentRev", current)
            .with_detail("path", page.path.as_str()));
    }
    // Its id follows its path, which would change: it cannot be written, so it cannot be renamed.
    if page.unreadable().is_some() {
        return Err(unreadable(page));
    }
    // The same short id; an adopted or hand-named file, which has none, gains one.
    let token = token_of(&page.path);
    let short = if page.adopted.is_none() && token.len() >= 8 && id.to_string().to_ascii_lowercase().ends_with(&token) {
        token
    } else {
        short_id(id, &|s| tree.tokens.contains(s))
    };
    let folder = page.folder();
    let old_name = page.path.rsplit('/').next().unwrap_or(&page.path);
    let new_stem = format!("{}-{short}", slug(page.meta.title.as_deref().unwrap_or("")));
    let new_name = format!("{new_stem}.md");
    let new_path = format!("{folder}/{new_name}");
    if new_path == page.path {
        return Ok(json!({ "page": id.to_string(), "rev": current, "path": new_path, "updatedLinks": [] }));
    }
    let plan = Plan {
        old_page: page.path.clone(),
        new_page: new_path.clone(),
        old_dir: page.children_dir().to_string(),
        new_dir: format!("{folder}/{new_stem}"),
    };
    let old_stem = strip_md(old_name).unwrap_or(old_name);
    if taken(ctx, folder, old_name, &new_name, false)? {
        return Err(name_taken(&plan.new_page));
    }
    if taken(ctx, folder, old_stem, &new_stem, true)? {
        return Err(name_taken(&plan.new_dir));
    }
    let mut files = vec![page.path.clone()];
    files.extend(files_below(ctx, &plan.old_dir)?);
    let deepest = files.iter().filter_map(|f| plan.map(f)).map(|p| folders_of_file(&p)).max().unwrap_or(0);
    depth_check(deepest, "page")?;
    let ops = files.len() * 2;
    if ops > OPS_MAX {
        return Err(too_many());
    }
    let moved = relocate(ctx, &tree, page, &plan, &files, None, ops)?;
    let mut result = json!({ "page": id.to_string(), "rev": moved.rev, "path": new_path, "updatedLinks": moved.updated_links });
    add_notices(&mut result, moved.notices);
    Ok(result)
}

pub(crate) fn specs() -> [CommandSpec; 3] {
    [
        CommandSpec {
            id: "page.list",
            label: "List pages",
            location: "Page › List",
            shortcut: None,
            params: ParamsSchema(&LIST_FIELDS),
            mutates: false,
            enabled,
            run: Handler::Apply(list),
        },
        CommandSpec {
            id: "page.move",
            label: "Move page",
            location: "Page › Move to…",
            shortcut: Some("Mod+Shift+P"),
            params: ParamsSchema(&MOVE_FIELDS),
            mutates: true,
            enabled,
            run: Handler::Apply(page_move),
        },
        CommandSpec {
            id: "page.renameFile",
            label: "Rename file to match title",
            location: "Page › Rename file to match title",
            shortcut: None,
            params: ParamsSchema(&RENAME_FILE_FIELDS),
            mutates: true,
            enabled,
            run: Handler::Apply(rename_file),
        },
    ]
}
