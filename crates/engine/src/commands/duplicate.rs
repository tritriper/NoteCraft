//! `page.duplicate` (commands.md §3, SPEC §5.1.1, US-L1-16): copies a page, and with
//! `withChildren` its subtree, under new ids and file names, right after the original. The copies
//! are new files staged in one go, so they are one transaction and one undo step. A copy's bytes
//! are the original's except for the lines of `id`, `created` and, on the page itself, `title` and
//! `order`, and for links by path that would not reach the originals from the copy's place: they
//! are rewritten as `page.move` rewrites them. Attachments are shared.

use std::collections::{HashMap, HashSet};

use notecraft_md::frontmatter;
use notecraft_md::links::destinations;
use notecraft_model::{Id, order, short_id, slug};
use serde_json::{Map, Value, json};

use super::page::{
    barred, depth_check, folded_names, folders_of_file, front_matter_too_large, keyed_text, read_text, required_id, rev_of, stage_rewrites,
    timestamp, unreadable, unsupported_order,
};
use super::tree::{FILE_MAX, MOVE_BYTES_MAX, OPS_MAX, files_below, resolver, rewritable, rewrite_copy};
use crate::conflicts;
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::linkpath;
use crate::pages::{Page, Tree, duplicate as duplicate_id, scan, strip_md};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// What the copy's title ends with (SPEC §5.1.1).
const COPY_SUFFIX: &str = " (copy)";
/// A title, in characters (file-format §10).
const TITLE_MAX: usize = 1_000;
/// The most links one copied page may hold for the check of links left behind.
const LINKS_MAX: usize = 100_000;
/// The most pages the notices name.
const NOTICES_MAX: usize = 200;
const DATABASE_FILE: &str = "database.md";

static FIELDS: [Field; 2] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page to copy" },
    Field { name: "withChildren", kind: Kind::Bool, required: false, description: "also copy the pages below it (default false)" },
];

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

fn too_many() -> CmdError {
    CmdError::new(ErrorCode::Io, "too many files for one transaction").with_detail("reason", "too_many_files")
}

fn copy_title(title: &str) -> String {
    if title.is_empty() {
        return COPY_SUFFIX.trim_start().to_string();
    }
    let kept: String = title.chars().take(TITLE_MAX - COPY_SUFFIX.len()).collect();
    format!("{kept}{COPY_SUFFIX}")
}

/// The pages below `page` that are copied: those not in the trash. A database below it (L2) is
/// refused rather than left out.
fn subtree<'a>(ctx: &Ctx<'_>, tree: &'a Tree, page: &Page) -> Result<Vec<&'a Page>, CmdError> {
    let (pages, hidden): (Vec<&Page>, Vec<&Page>) = tree.descendants(page).into_iter().partition(|d| !tree.is_hidden(d));
    let skipped: Vec<String> = hidden.iter().map(|p| format!("{}/", p.children_dir())).collect();
    let database = files_below(ctx, page.children_dir())?
        .into_iter()
        .find(|f| f.rsplit('/').next() == Some(DATABASE_FILE) && !skipped.iter().any(|s| f.starts_with(s.as_str())));
    if let Some(path) = database {
        return Err(CmdError::new(ErrorCode::Unsupported, "a database below this page cannot be duplicated yet; nothing was written")
            .with_detail("reason", "database")
            .with_detail("path", path));
    }
    Ok(pages)
}

/// The folder a file in `old` goes to: the nearest mapped folder above it, then the same names.
fn new_folder(map: &HashMap<String, String>, old: &str) -> String {
    let mut at = old;
    loop {
        if let Some(new) = map.get(at) {
            return format!("{new}{}", old.get(at.len()..).unwrap_or(""));
        }
        match at.rsplit_once('/') {
            Some((up, _)) => at = up,
            None => return old.to_string(),
        }
    }
}

/// How many links of a copy that the rewrite leaves alone (a query, a form it cannot rewrite
/// safely) resolved at the original's place and resolve to nothing at the copy's (a link by short
/// id still finds the original).
fn left_behind(ctx: &Ctx<'_>, tree: &Tree, text: &str, from_old: &str, from_new: &str) -> Result<usize, CmdError> {
    let found = destinations(text, LINKS_MAX).map_err(|_| {
        CmdError::new(ErrorCode::Io, format!("{from_old} holds too many links to copy safely; nothing was written"))
            .with_detail("reason", "link_limit")
            .with_detail("path", from_old)
    })?;
    let mut count = 0;
    for d in found.into_iter().filter(|d| !rewritable(d, from_old)) {
        let Some(path) = linkpath::plain_path(&d.dest) else { continue };
        let (Some(named), Some(copied)) =
            (linkpath::join(linkpath::folder_of(from_old), &path), linkpath::join(linkpath::folder_of(from_new), &path))
        else {
            continue;
        };
        if named == copied {
            continue;
        }
        let by_short_id = strip_md(&named).is_some_and(|stem| {
            let token = stem.rsplit(['-', '/']).next().unwrap_or(stem);
            tree.pages.iter().any(|p| p.adopted.is_none() && p.id.ends_with_short(token))
        });
        if !by_short_id && matches!(ctx.peek(&named, 1), Ok(Some(_))) && !matches!(ctx.peek(&copied, 1), Ok(Some(_))) {
            count += 1;
        }
    }
    Ok(count)
}

/// The text of the copy of `page`: its own `id` and `created`, then `keys`.
fn copy_text(ctx: &Ctx<'_>, page: &Page, text: &str, id: Id, keys: &[(&str, String)]) -> Result<String, CmdError> {
    // An adopted file gets its front matter here, under the copy's id.
    let copy = Page { id, ..page.clone() };
    let mut out = keyed_text(ctx, &copy, text, "id", Some(&id.to_string()))?;
    let created = timestamp(id.timestamp_ms())?;
    for (key, value) in std::iter::once(&("created", created)).chain(keys) {
        out = frontmatter::set_key(&out, key, Some(value)).map_err(|e| {
            if e == frontmatter::FrontMatterError::TooLarge {
                return front_matter_too_large(&page.path);
            }
            CmdError::new(ErrorCode::ReadOnly, format!("{}: the front matter cannot take the copy's keys ({e})", page.path))
                .with_detail("reason", "oversized")
                .with_detail("path", page.path.as_str())
        })?;
    }
    Ok(out)
}

fn duplicate(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let given = required_id(p, "page")?;
    let with_children = p.get("withChildren").and_then(Value::as_bool).unwrap_or(false);
    let tree = scan(ctx)?;
    let id = tree.resolve(&given, "page")?;
    let page = tree.live(id, Some("page"))?;
    let mut below = if with_children { subtree(ctx, &tree, page)? } else { Vec::new() };
    if let Some(bad) = std::iter::once(page).chain(below.iter().copied()).find(|q| q.unreadable().is_some()) {
        // Conflict markers in a front matter make it unreadable: that is a conflict first.
        read_text(ctx, bad)?;
        return Err(unreadable(bad));
    }

    // Right after the original among its siblings.
    // A folder that can never have a file has no key to change: it does not stand in the way.
    let names = folded_names(ctx, page.folder())?;
    let siblings: Vec<&Page> = tree.shown_in(page.folder()).into_iter().filter(|s| s.path == page.path || barred(ctx, s, &names).is_none()).collect();
    let at = siblings.iter().position(|s| s.path == page.path).map_or(siblings.len(), |i| i + 1);
    let keys: Vec<Option<&str>> = siblings.iter().map(|s| s.key()).collect();
    let placed = order::place(&keys, at).ok_or_else(unsupported_order)?;
    if below.len() + 1 + placed.rewrites.len() > OPS_MAX {
        return Err(too_many());
    }

    // Ids in the order of the originals' ids, so that pages ordered by id stay in that order.
    below.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));
    let mut tokens: HashSet<String> = tree.tokens.clone();
    let mut planned: Vec<(&Page, Id, String)> = Vec::new();
    for q in std::iter::once(page).chain(below) {
        let new = ctx.new_id()?;
        let short = short_id(new, &|s| tokens.contains(s));
        tokens.insert(short.clone());
        planned.push((q, new, short));
    }

    // Parents before children, so that each file finds its folder's new name.
    let mut by_depth: Vec<usize> = (0..planned.len()).collect();
    by_depth.sort_by_key(|&i| planned.get(i).map(|(q, _, _)| (q.path.matches('/').count(), q.path.clone())));
    let mut folders: HashMap<String, String> = HashMap::new();
    let mut paths: Vec<String> = vec![String::new(); planned.len()];
    let title = copy_title(page.meta.title.as_deref().unwrap_or(""));
    for i in by_depth {
        let Some((q, _, short)) = planned.get(i) else { continue };
        let is_root = q.path == page.path;
        let folder = if is_root { q.folder().to_string() } else { new_folder(&folders, q.folder()) };
        let name = if is_root { title.as_str() } else { q.meta.title.as_deref().unwrap_or("") };
        let path = format!("{folder}/{}-{short}.md", slug(name));
        depth_check(folders_of_file(&path), "page")?;
        if ctx.peek(&path, 1)?.is_some() {
            return Err(CmdError::new(ErrorCode::Io, "a file with that name exists").with_detail("path", path).with_detail("reason", "exists"));
        }
        folders.entry(q.children_dir().to_string()).or_insert_with(|| strip_md(&path).unwrap_or(&path).to_string());
        if let Some(slot) = paths.get_mut(i) {
            *slot = path;
        }
    }

    let doubled = conflicts::duplicated(&tree);
    if let Some((q, _, _)) = planned.iter().find(|(q, _, _)| doubled.contains(&q.path)) {
        return Err(duplicate_id(q.id, &tree.find(q.id)));
    }

    let resolver = resolver(&tree);
    let mut bytes_read = 0usize;
    let mut created: Vec<String> = Vec::new();
    let mut notices: Vec<Value> = Vec::new();
    let mut root_rev = String::new();
    let mut dropped = 0usize;
    for ((q, new, _), path) in planned.iter().zip(&paths) {
        let too_large = || {
            CmdError::new(ErrorCode::Io, format!("{} is too large to copy", q.path))
                .with_detail("reason", "too_large")
                .with_detail("path", q.path.as_str())
        };
        if ctx.peek(&q.path, FILE_MAX + 1)?.is_some_and(|h| h.len() > FILE_MAX) {
            return Err(too_large());
        }
        let (text, bytes) = read_text(ctx, q)?;
        bytes_read += bytes.len();
        if bytes_read > MOVE_BYTES_MAX {
            return Err(too_large());
        }
        let is_root = q.path == page.path;
        let root_keys = [("title", frontmatter::scalar(&title)), ("order", frontmatter::scalar(&placed.key))];
        let broken = left_behind(ctx, &tree, &text, &q.path, path)?;
        let linked = rewrite_copy(&text, &q.path, path, &resolver)?;
        let out = copy_text(ctx, q, linked.as_deref().unwrap_or(&text), *new, if is_root { &root_keys } else { &[] })?;
        if is_root {
            root_rev = rev_of(out.as_bytes());
        }
        if broken > 0 && notices.len() >= NOTICES_MAX {
            dropped += 1;
        } else if broken > 0 {
            notices.push(json!({
                "code": "links_not_rewritten",
                "message": "Some links in this copy (links with a query, or written in a form that cannot be rewritten safely) do not work from the copy",
                "path": path,
                "count": broken,
            }));
        }
        ctx.write(path, out.as_bytes());
        created.push(new.to_string());
    }

    if dropped > 0 {
        notices.push(json!({ "code": "notices_truncated", "message": "More pages have links that do not work from the copy than are listed", "count": dropped }));
    }

    // Neighbours that had to get a key of their own.
    let updated_order = stage_rewrites(ctx, &siblings, &placed.rewrites)?;

    let mut result = json!({ "page": created.first(), "rev": root_rev, "path": paths.first(), "created": created });
    if let Some(o) = result.as_object_mut() {
        if !updated_order.is_empty() {
            o.insert("updatedOrder".to_string(), json!(updated_order));
        }
        if !notices.is_empty() {
            o.insert("notices".to_string(), Value::Array(notices));
        }
    }
    Ok(result)
}

pub(crate) fn specs() -> [CommandSpec; 1] {
    [CommandSpec {
        id: "page.duplicate",
        label: "Duplicate page",
        location: "Page › Duplicate",
        shortcut: None,
        params: ParamsSchema(&FIELDS),
        mutates: true,
        enabled,
        run: Handler::Apply(duplicate),
    }]
}
