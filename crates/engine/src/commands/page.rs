//! `page.create`, `page.rename`, `page.trash`, `page.restore`, `page.delete` and
//! `page.emptyTrash` (commands.md §3, ADR 0014). Each reads the page tree, stages file changes
//! and returns; the session commits them as one transaction and one undo step.

use std::collections::HashSet;

use notecraft_md::frontmatter::{self, Meta};
use notecraft_model::{Id, order, short_id, slug};
use notecraft_store::{JOURNAL_MAX_OPS, digest, format_created};
use serde_json::{Map, Value, json};

use crate::ctx::Ctx;
use crate::emoji;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::files::EntryKind;
use crate::pages::{Adopted, IdRef, Page, ROOT, Tree, scan};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// A title, in characters (file-format §10).
const TITLE_MAX: usize = 1_000;
/// Whole-page Markdown, in bytes (commands.md §1.0: the page file limit, file-format §10).
const MARKDOWN_MAX: usize = 10 << 20;
/// The longest icon parameter, in characters (one emoji sequence).
const ICON_MAX: usize = emoji::MAX_CHARS;
/// What a refused icon is told.
const NOT_AN_EMOJI: &str = "an icon is one emoji";
/// The most folders a file may sit in below `pages/` (file-format §10).
pub(super) const FOLDER_DEPTH_MAX: usize = 32;
/// The most files one delete stages.
const DELETE_MAX_FILES: usize = JOURNAL_MAX_OPS - 1;

static CREATE_FIELDS: [Field; 5] = [
    Field { name: "title", kind: Kind::String { max_len: TITLE_MAX }, required: false, description: "the page title; empty when absent" },
    Field { name: "parent", kind: Kind::Id, required: false, description: "the page to create it under; absent: a root page" },
    Field { name: "after", kind: Kind::Id, required: false, description: "a sibling to place it after; absent: last" },
    Field { name: "markdown", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: false, description: "the body, as Markdown (at most 10 MiB)" },
    Field { name: "icon", kind: Kind::String { max_len: ICON_MAX }, required: false, description: "one emoji" },
];
static RENAME_FIELDS: [Field; 3] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "title", kind: Kind::String { max_len: TITLE_MAX }, required: true, description: "the new title" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static PAGE_FIELD: [Field; 1] = [Field { name: "page", kind: Kind::Id, required: true, description: "the page" }];
static SET_ICON_FIELDS: [Field; 3] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "icon", kind: Kind::StringOrNull { max_len: ICON_MAX }, required: true, description: "one emoji; null removes the icon" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static DELETE_FIELDS: [Field; 2] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page; it must be in the trash" },
    Field {
        name: "path",
        kind: Kind::String { max_len: 4096 },
        required: false,
        description: "the file of one copy of a duplicated id, relative to the notecraft folder; the trash rule then does not apply",
    },
];

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

pub(super) fn invalid(field: &str, message: &str) -> CmdError {
    CmdError::invalid(Some(field), format!("{field}: {message}"))
}

/// An id parameter as given (a whole id or a short id); the page tree resolves it (`Tree::resolve`).
pub(super) fn id_param(p: &Map<String, Value>, name: &str) -> Result<Option<IdRef>, CmdError> {
    match p.get(name).and_then(Value::as_str) {
        Some(s) => IdRef::parse(s).map(Some).ok_or_else(|| invalid(name, "not an id")),
        None => Ok(None),
    }
}

pub(super) fn required_id(p: &Map<String, Value>, name: &str) -> Result<IdRef, CmdError> {
    id_param(p, name)?.ok_or_else(|| invalid(name, "required"))
}

/// The id `r` names in `tree`, when the parameter was given.
pub(super) fn resolved(tree: &Tree, r: Option<&IdRef>, field: &str) -> Result<Option<Id>, CmdError> {
    r.map(|r| tree.resolve(r, field)).transpose()
}

/// `invalid_params` (`details.reason = "depth"`): a file would sit in more than 32 folders below
/// `pages/` (file-format §10). `folders` is how many its folder has.
pub(super) fn depth_check(folders: usize, field: &str) -> Result<(), CmdError> {
    if folders > FOLDER_DEPTH_MAX {
        return Err(invalid(field, &format!("pages nest at most {FOLDER_DEPTH_MAX} folders deep below pages/")).with_detail("reason", "depth"));
    }
    Ok(())
}

/// The folders between `pages/` and a file or folder at `path`: `pages/a.md` is in none,
/// `pages/a/b.md` in one.
pub(super) fn folders_of_file(path: &str) -> usize {
    path.matches('/').count().saturating_sub(1)
}

fn title_param(p: &Map<String, Value>) -> Result<String, CmdError> {
    let title = p.get("title").and_then(Value::as_str).unwrap_or("");
    if title.chars().any(char::is_control) {
        return Err(invalid("title", "a title cannot hold a control character or a line break"));
    }
    Ok(title.to_string())
}

fn usable_title(t: &str) -> bool {
    t.chars().count() <= TITLE_MAX && !t.chars().any(char::is_control)
}

pub(super) fn rev_of(bytes: &[u8]) -> String {
    digest(bytes).chars().take(10).collect()
}

pub(super) fn timestamp(ms: u64) -> Result<String, CmdError> {
    format_created(ms).ok_or_else(|| CmdError::new(ErrorCode::Io, "the clock is outside the years 0 to 9999").with_detail("reason", "clock"))
}

pub(super) fn unsupported_order() -> CmdError {
    CmdError::new(ErrorCode::Unsupported, "the order keys of the siblings leave no room at that place; nothing was written")
        .with_detail("reason", "order_keys_unusable")
}

/// A page's file as text, checked: readable, UTF-8, no conflict markers (file-format §11), a
/// front matter that is not oversized.
pub(super) fn read_text(ctx: &Ctx<'_>, page: &Page) -> Result<(String, Vec<u8>), CmdError> {
    let bytes = ctx.read(&page.path)?.ok_or_else(|| CmdError::new(ErrorCode::NotFound, format!("no page {}", page.id)))?;
    let text = String::from_utf8(bytes.clone()).map_err(|_| {
        CmdError::new(ErrorCode::Corrupt, format!("{} is not UTF-8 text", page.path))
            .with_detail("path", page.path.as_str())
            .with_detail("reason", "utf8")
    })?;
    if frontmatter::has_conflict_markers(&text) {
        return Err(CmdError::new(ErrorCode::Conflict, format!("{} has conflict markers; an ordinary command never changes it", page.path))
            .with_detail("reason", "conflicted")
            .with_detail("path", page.path.as_str()));
    }
    Ok((text, bytes))
}

fn front_matter_error(page: &Page, e: frontmatter::FrontMatterError) -> CmdError {
    match e {
        frontmatter::FrontMatterError::TooLarge => {
            CmdError::new(ErrorCode::ReadOnly, format!("{}: the front matter is larger than 64 KiB", page.path))
                .with_detail("reason", "oversized")
                .with_detail("path", page.path.as_str())
        }
        frontmatter::FrontMatterError::Missing | frontmatter::FrontMatterError::Unreadable => {
            CmdError::new(ErrorCode::Corrupt, format!("{}: the front matter cannot be read", page.path))
                .with_detail("reason", "front_matter")
                .with_detail("path", page.path.as_str())
        }
    }
}

/// `read_only`: the page's front matter cannot be used (`details.reason`: `oversized` or
/// `unreadable`), so no command rewrites it (file-format §4.0); it is fixed in source mode.
pub(super) fn unreadable(page: &Page) -> CmdError {
    let reason = page.unreadable().unwrap_or("unreadable");
    CmdError::new(ErrorCode::ReadOnly, format!("{}: the metadata of this page could not be read ({reason}); it is kept as it is", page.path))
        .with_detail("reason", reason)
        .with_detail("path", page.path.as_str())
}

/// The text of an adopted file after its first write: a front matter with the derived `id`, the
/// `title` (the file stem unless the file has one) and `created` (now), then `key`, on top of the
/// body bytes, which stay as they are (file-format §4.1, ADR 0015).
fn first_write(ctx: &Ctx<'_>, page: &Page, text: &str, kind: Adopted, key: &str, value: Option<&str>) -> Result<String, CmdError> {
    let fail = |e| front_matter_error(page, e);
    let mut out = if kind == Adopted::NoFrontMatter {
        let (bom, rest) = if text.starts_with('\u{FEFF}') { ("\u{FEFF}", text.get('\u{FEFF}'.len_utf8()..).unwrap_or("")) } else { ("", text) };
        let crlf = rest.contains("\r\n") && !rest.replace("\r\n", "").contains('\n');
        let eol = if crlf { "\r\n" } else { "\n" };
        format!("{bom}---{eol}---{eol}{rest}")
    } else {
        text.to_string()
    };
    out = frontmatter::set_key(&out, "id", Some(&page.id.to_string())).map_err(fail)?;
    for name in ["title", "created"] {
        if name == key || frontmatter::read_entries(&out).map_err(fail)?.iter().any(|e| e.key == name) {
            continue;
        }
        let v = if name == "title" { frontmatter::scalar(page.meta.title.as_deref().unwrap_or("")) } else { timestamp(ctx.now_ms()?)? };
        out = frontmatter::set_key(&out, name, Some(&v)).map_err(fail)?;
    }
    frontmatter::set_key(&out, key, value).map_err(fail)
}

/// The text of `page` with `key` set (`None` removes it), and nothing else changed. An adopted file
/// gets its front matter with this write; one whose front matter cannot be read is refused.
pub(super) fn keyed_text(ctx: &Ctx<'_>, page: &Page, text: &str, key: &str, value: Option<&str>) -> Result<String, CmdError> {
    match page.adopted {
        None => frontmatter::set_key(text, key, value).map_err(|e| front_matter_error(page, e)),
        Some(Adopted::Unreadable(_)) => Err(unreadable(page)),
        Some(kind) => first_write(ctx, page, text, kind, key, value),
    }
}

/// Stages `key` on `page` and returns the new revision (see [`keyed_text`]).
pub(super) fn stage_key(ctx: &mut Ctx<'_>, page: &Page, text: &str, key: &str, value: Option<&str>) -> Result<String, CmdError> {
    let new = keyed_text(ctx, page, text, key, value)?;
    if new != text {
        ctx.write(&page.path, new.as_bytes());
    }
    Ok(rev_of(new.as_bytes()))
}

fn create(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let title = title_param(p)?;
    let icon = p.get("icon").and_then(Value::as_str);
    if let Some(i) = icon
        && !emoji::is_single_emoji(i)
    {
        return Err(invalid("icon", NOT_AN_EMOJI));
    }
    let (parent_ref, after_ref) = (id_param(p, "parent")?, id_param(p, "after")?);
    let (given, body) = frontmatter::split_front_matter(p.get("markdown").and_then(Value::as_str).unwrap_or(""));
    let dropped = given.is_some();
    // SPEC §5.1.13: of a front matter in `markdown` only `title` and `icon` count, and explicit
    // parameters win. A value that would not be valid as a parameter is ignored.
    let given = given.unwrap_or_default();
    let title = if p.contains_key("title") { title } else { given.title.filter(|t| usable_title(t)).unwrap_or(title) };
    let icon_dropped = icon.is_none() && given.icon.as_deref().is_some_and(|i| !emoji::is_single_emoji(i));
    let icon = if icon.is_some() { icon.map(str::to_string) } else { given.icon.filter(|i| emoji::is_single_emoji(i)) };
    let tree = scan(ctx)?;
    let (parent_id, after_id) = (resolved(&tree, parent_ref.as_ref(), "parent")?, resolved(&tree, after_ref.as_ref(), "after")?);
    let parent = parent_id.map(|id| tree.live(id, Some("parent"))).transpose()?;
    let after = after_id.map(|id| tree.live(id, Some("after"))).transpose()?;
    let dir = match (parent, after) {
        (Some(pa), Some(af)) if af.folder() != pa.children_dir() => return Err(invalid("after", "not a child of parent")),
        (Some(pa), _) => pa.children_dir().to_string(),
        (None, Some(af)) => af.folder().to_string(),
        (None, None) => ROOT.to_string(),
    };
    // The new file sits in `dir`: one folder per `/` below `pages`.
    depth_check(dir.matches('/').count(), "parent")?;
    let siblings = tree.in_folder(&dir);
    let key = match after {
        Some(af) => {
            let a = af.meta.order.as_deref().filter(|k| order::is_usable(k)).ok_or_else(unsupported_order)?;
            let next = siblings.iter().filter_map(|s| s.meta.order.as_deref()).filter(|k| order::is_usable(k) && *k > a).min();
            order::between(Some(a), next).ok_or_else(unsupported_order)?
        }
        None => order::after_all(siblings.iter().filter_map(|s| s.meta.order.as_deref())).ok_or_else(unsupported_order)?,
    };
    let id = ctx.new_id()?;
    let short = short_id(id, &|s| tree.tokens.contains(s));
    let path = format!("{dir}/{}-{short}.md", slug(&title));
    if ctx.peek(&path, 1)?.is_some() {
        return Err(CmdError::new(ErrorCode::Io, "a file with that name exists").with_detail("path", path).with_detail("reason", "exists"));
    }
    let meta =
        Meta { id: Some(id.to_string()), title: Some(title), order: Some(key), icon, created: Some(timestamp(id.timestamp_ms())?), trashed: None };
    let text = frontmatter::new_page(&meta, body);
    ctx.write(&path, text.as_bytes());
    let mut result = json!({ "page": id.to_string(), "rev": rev_of(text.as_bytes()), "path": path });
    if dropped && let Some(o) = result.as_object_mut() {
        let message = if icon_dropped {
            "The front matter in the Markdown was not kept, except its title; its icon is not one emoji and was not kept, and the parameters you gave win"
        } else {
            "The front matter in the Markdown was not kept, except its title and icon, and the parameters you gave win"
        };
        let notice = json!({ "code": "front_matter_ignored", "message": message });
        o.insert("notices".to_string(), json!([notice]));
    }
    Ok(result)
}

/// The page's text and revision; `conflict` when `expectedRev` names another revision.
fn read_expected(ctx: &Ctx<'_>, page: &Page, p: &Map<String, Value>) -> Result<(String, String), CmdError> {
    let (text, bytes) = read_text(ctx, page)?;
    let current = rev_of(&bytes);
    if let Some(want) = p.get("expectedRev").and_then(Value::as_str)
        && want != current
    {
        return Err(CmdError::new(ErrorCode::Conflict, format!("{} changed since revision {want}", page.path))
            .with_detail("currentRev", current)
            .with_detail("path", page.path.as_str()));
    }
    Ok((text, current))
}

fn set_icon(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let icon = p.get("icon").and_then(Value::as_str);
    if icon.is_some_and(|i| !emoji::is_single_emoji(i)) {
        return Err(invalid("icon", NOT_AN_EMOJI));
    }
    let given = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&given, "page")?;
    let page = tree.live(id, Some("page"))?;
    let (text, current) = read_expected(ctx, page, p)?;
    // Nothing to write when the page already has that icon, or has no `icon` line to remove.
    let has = frontmatter::read_entries(&text).is_ok_and(|e| e.iter().any(|e| e.key == "icon"));
    let same = match icon {
        Some(i) => frontmatter::read_meta(&text).ok().and_then(|m| m.icon).is_some_and(|have| have == i),
        None => !has && page.unreadable().is_none(),
    };
    let rev = if same { current } else { stage_key(ctx, page, &text, "icon", icon.map(frontmatter::scalar).as_deref())? };
    Ok(json!({ "page": id.to_string(), "rev": rev }))
}

fn rename(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let title = title_param(p)?;
    let given = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&given, "page")?;
    let page = tree.live(id, Some("page"))?;
    let (text, current) = read_expected(ctx, page, p)?;
    let same = frontmatter::read_meta(&text).ok().and_then(|m| m.title).is_some_and(|t| t == title);
    let rev = if same { current } else { stage_key(ctx, page, &text, "title", Some(&frontmatter::scalar(&title)))? };
    // No page mentions another until the link index exists (US-L1-09).
    Ok(json!({ "page": id.to_string(), "rev": rev, "updatedMentions": [] }))
}

fn trash(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let given = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&given, "page")?;
    let page = tree.live(id, Some("page"))?;
    let (text, _) = read_text(ctx, page)?;
    let now = timestamp(ctx.now_ms()?)?;
    let rev = stage_key(ctx, page, &text, "trashed", Some(&now))?;
    Ok(json!({ "page": id.to_string(), "rev": rev }))
}

fn restore(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let given = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&given, "page")?;
    let page = tree.one(id, Some("page"))?;
    if page.meta.trashed.is_none() {
        return Err(CmdError::new(ErrorCode::NotFound, format!("page {id} is not in the trash"))
            .with_detail("field", "page")
            .with_detail("reason", "not_trashed"));
    }
    let (text, _) = read_text(ctx, page)?;
    // A `trashed` key with `false`, `null` or no value is already "not in the trash": nothing to
    // write (file-format §4.1).
    let rev = if page.is_trashed() { stage_key(ctx, page, &text, "trashed", None)? } else { rev_of(text.as_bytes()) };
    let mut restored = Vec::new();
    for ancestor in tree.ancestors(page).into_iter().filter(|a| a.is_trashed()) {
        let (text, _) = read_text(ctx, ancestor)?;
        stage_key(ctx, ancestor, &text, "trashed", None)?;
        restored.push(ancestor.id.to_string());
    }
    Ok(json!({ "page": id.to_string(), "rev": rev, "restoredAncestors": restored }))
}

const DB_FILE: &str = "database.md";

fn too_many() -> CmdError {
    CmdError::new(ErrorCode::Io, "too many files for one transaction").with_detail("reason", "too_many_files")
}

fn too_deep() -> CmdError {
    CmdError::new(ErrorCode::Io, "the folder is nested too deeply").with_detail("reason", "scan_limit")
}

/// Adds `path` to what a delete removes; refuses when that is more than one transaction holds.
fn take(out: &mut Vec<String>, path: String) -> Result<(), CmdError> {
    out.push(path);
    if out.len() > DELETE_MAX_FILES { Err(too_many()) } else { Ok(()) }
}

/// Collects what a delete removes below `folder`: the pages the scan found and every file of a
/// database folder (its rows included). Any other file is left alone and never read
/// (file-format §4.4).
fn files_below(ctx: &Ctx<'_>, known: &HashSet<&str>, folder: &str, out: &mut Vec<String>) -> Result<(), CmdError> {
    let mut stack = vec![(folder.to_string(), 0usize, false)];
    while let Some((dir, depth, in_database)) = stack.pop() {
        let entries = ctx.list(&dir)?;
        let database = in_database || entries.iter().any(|e| e.kind == EntryKind::File && e.name == DB_FILE);
        for e in entries {
            let path = format!("{dir}/{}", e.name);
            match e.kind {
                EntryKind::File if database || known.contains(path.as_str()) => take(out, path)?,
                EntryKind::File | EntryKind::Other => {}
                // A folder whose name starts with `.` belongs to other tools (file-format §9.2).
                EntryKind::Dir if e.name.starts_with('.') => {}
                EntryKind::Dir if depth < 64 => stack.push((path, depth + 1, database)),
                EntryKind::Dir => return Err(too_deep()),
            }
        }
    }
    Ok(())
}

/// Stages the removal of each page and of what lies below it; returns the ids removed.
fn remove_subtrees(ctx: &mut Ctx<'_>, tree: &Tree, roots: &[&Page]) -> Result<Vec<String>, CmdError> {
    let known: HashSet<&str> = tree.pages.iter().map(|p| p.path.as_str()).collect();
    let mut files: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for page in roots {
        take(&mut files, page.path.clone())?;
        ids.push(page.id.to_string());
        for d in tree.descendants(page) {
            ids.push(d.id.to_string());
        }
        files_below(ctx, &known, page.children_dir(), &mut files)?;
    }
    files.sort();
    files.dedup();
    ids.dedup();
    if files.len() > DELETE_MAX_FILES {
        return Err(too_many());
    }
    for f in &files {
        ctx.remove(f);
    }
    Ok(ids)
}

fn delete(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let given = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&given, "page")?;
    let found = tree.find(id);
    let page = match p.get("path").and_then(Value::as_str) {
        Some(path) => {
            if found.is_empty() {
                return Err(CmdError::new(ErrorCode::NotFound, format!("no page {id}")).with_detail("field", "page"));
            }
            *found.iter().find(|c| c.path == path).ok_or_else(|| invalid("path", "not a copy of page"))?
        }
        None => {
            let page = tree.one(id, Some("page"))?;
            if !page.is_trashed() {
                return Err(CmdError::disabled("page.delete", "not_trashed"));
            }
            page
        }
    };
    let deleted = remove_subtrees(ctx, &tree, &[page])?;
    // No attachments exist until US-L1-06.
    Ok(json!({ "deleted": deleted, "removedAttachments": [] }))
}

fn empty_trash(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    let tree = scan(ctx)?;
    // The outermost trashed pages: what lies below them goes with them.
    let roots: Vec<&Page> = tree.pages.iter().filter(|pg| pg.is_trashed() && !tree.ancestors(pg).iter().any(|a| a.is_trashed())).collect();
    let deleted = remove_subtrees(ctx, &tree, &roots)?;
    Ok(json!({ "deleted": deleted }))
}

pub(crate) fn specs() -> [CommandSpec; 7] {
    let spec = |id, label, location, params, run| CommandSpec { id, label, location, shortcut: None, params, mutates: true, enabled, run };
    [
        CommandSpec {
            shortcut: Some("Mod+N"),
            ..spec("page.create", "New page", "Page › New page", ParamsSchema(&CREATE_FIELDS), Handler::Apply(create))
        },
        spec("page.rename", "Rename page", "Page › Rename", ParamsSchema(&RENAME_FIELDS), Handler::Apply(rename)),
        spec("page.setIcon", "Set page icon", "Page › Icon", ParamsSchema(&SET_ICON_FIELDS), Handler::Apply(set_icon)),
        spec("page.trash", "Move page to trash", "Page › Move to trash", ParamsSchema(&PAGE_FIELD), Handler::Apply(trash)),
        spec("page.restore", "Restore page", "Trash › Restore", ParamsSchema(&PAGE_FIELD), Handler::Apply(restore)),
        spec("page.delete", "Delete page permanently", "Trash › Delete permanently", ParamsSchema(&DELETE_FIELDS), Handler::Apply(delete)),
        spec("page.emptyTrash", "Empty trash", "Trash › Empty trash", ParamsSchema::NONE, Handler::Apply(empty_trash)),
    ]
}
