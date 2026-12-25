//! `page.create`, `page.rename`, `page.setMarkdown`, `page.trash`, `page.restore`, `page.delete`
//! and `page.emptyTrash` (commands.md §3, ADR 0014). Each reads the page tree, stages file changes
//! and returns; the session commits them as one transaction and one undo step.

use std::collections::HashSet;

use notecraft_md::frontmatter::{self, Meta};
use notecraft_model::{Id, order, short_id, slug};
use notecraft_store::{JOURNAL_MAX_OPS, digest, format_created};
use serde_json::{Map, Value, json};

use super::attachment::remove_unnamed;
use super::tree::OPS_MAX;
use crate::conflicts;
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::files::EntryKind;
use crate::pages::{Adopted, IdRef, Page, ROOT, Tree, case_folded, conflict_ids, identify, scan};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;
use notecraft_model::emoji;

/// A title, in characters (file-format §10).
pub(crate) const TITLE_MAX: usize = 1_000;
/// Whole-page Markdown, in bytes (commands.md §1.0: the page file limit, file-format §10).
/// The most Markdown a page holds (file-format §10).
pub(crate) const PAGE_MAX: usize = 10 << 20;
/// The largest page file: 10 MiB with a whole front matter on top, so that the biggest Markdown
/// `page.create` takes makes a page that can still be changed. A bigger file opens read-only, and
/// no command makes one.
pub(crate) const PAGE_FILE_MAX: usize = PAGE_MAX + frontmatter::MAX_BYTES;
const MARKDOWN_MAX: usize = PAGE_MAX;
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
static SET_MARKDOWN_FIELDS: [Field; 3] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field {
        name: "text",
        kind: Kind::Text { max_bytes: PAGE_FILE_MAX },
        required: true,
        description: "the whole file, front matter and body (at most 10 MiB; 64 KiB more for a page that is that big already)",
    },
    Field { name: "expectedRev", kind: Kind::String { max_len: 64 }, required: true, description: "the revision of the file the text was made from" },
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

pub(crate) fn rev_of(bytes: &[u8]) -> String {
    digest(bytes).chars().take(10).collect()
}

pub(super) fn timestamp(ms: u64) -> Result<String, CmdError> {
    format_created(ms).ok_or_else(|| CmdError::new(ErrorCode::Io, "the clock is outside the years 0 to 9999").with_detail("reason", "clock"))
}

pub(super) fn unsupported_order() -> CmdError {
    CmdError::new(ErrorCode::Unsupported, "the order keys of the siblings leave no room at that place; nothing was written")
        .with_detail("reason", "order_keys_unusable")
}

/// The bytes of a page's file. A folder without its page has no file, so it reads as empty
/// without its path being opened: on a case-insensitive file system that path can name another
/// file.
pub(super) fn file_bytes(ctx: &Ctx<'_>, page: &Page) -> Result<Option<Vec<u8>>, CmdError> {
    if page.adopted == Some(Adopted::Folder) {
        return Ok(Some(Vec::new()));
    }
    ctx.read(&page.path)
}

/// The names in `folder`, case folded.
pub(super) fn folded_names(ctx: &Ctx<'_>, folder: &str) -> Result<HashSet<String>, CmdError> {
    Ok(ctx.list(folder)?.iter().map(|e| case_folded(&e.name)).collect())
}

/// Why the file of a folder without its page can never be written; `None` for every other page.
/// `names` are the [`folded_names`] of the page's folder.
pub(super) fn barred(ctx: &Ctx<'_>, page: &Page, names: &HashSet<String>) -> Option<CmdError> {
    if page.adopted != Some(Adopted::Folder) {
        return None;
    }
    let name = case_folded(page.path.rsplit('/').next().unwrap_or_default());
    let error = if name == DB_FILE {
        CmdError::new(ErrorCode::Unsupported, "a folder named `database` cannot become a page: its file would mark a database")
            .with_detail("reason", "reserved_name")
    } else if names.contains(&name) || !matches!(ctx.peek(&page.path, 1), Ok(None)) {
        // The names can differ in more than case: a file system that ignores how an accent is
        // coded opens another file under this path.
        CmdError::new(ErrorCode::Io, format!("{}: a file with that name exists, in another spelling; nothing was written", page.path))
            .with_detail("reason", "exists")
    } else {
        return None;
    };
    Some(error.with_detail("path", page.path.as_str()))
}

/// A page's file as text, checked: readable, UTF-8, no conflict markers (file-format §11), a
/// front matter that is not oversized.
pub(super) fn read_text(ctx: &Ctx<'_>, page: &Page) -> Result<(String, Vec<u8>), CmdError> {
    let (text, bytes) = read_source(ctx, page)?;
    if bytes.len() > PAGE_FILE_MAX {
        return Err(page_too_large(page));
    }
    if frontmatter::has_conflict_markers(&text) {
        return Err(conflicts::has_markers(&page.path));
    }
    Ok((text, bytes))
}

/// The whole file of a page, conflict markers included.
pub(super) fn read_source(ctx: &Ctx<'_>, page: &Page) -> Result<(String, Vec<u8>), CmdError> {
    let bytes = file_bytes(ctx, page)
        // The store does not read a file far over the limit: say why.
        .map_err(|e| {
            if ctx.peek(&page.path, PAGE_FILE_MAX + 1).is_ok_and(|h| h.is_some_and(|h| h.len() > PAGE_FILE_MAX)) { page_too_large(page) } else { e }
        })?
        .ok_or_else(|| CmdError::new(ErrorCode::NotFound, format!("no page {}", page.id)))?;
    let text = String::from_utf8(bytes.clone()).map_err(|_| {
        CmdError::new(ErrorCode::Corrupt, format!("{} is not UTF-8 text", page.path))
            .with_detail("path", page.path.as_str())
            .with_detail("reason", "utf8")
    })?;
    Ok((text, bytes))
}

fn page_too_large(page: &Page) -> CmdError {
    CmdError::new(ErrorCode::ReadOnly, format!("{}: the page is over 10 MiB; it is read-only", page.path))
        .with_detail("reason", "pageTooLarge")
        .with_detail("path", page.path.as_str())
}

/// `invalid_params`: the command would write a front matter over the limit (file-format §10).
pub(super) fn front_matter_too_large(path: &str) -> CmdError {
    CmdError::invalid(None, format!("{path}: the front matter would be over 64 KiB or 1,000 keys; nothing was written"))
        .with_detail("reason", "frontMatterTooLarge")
        .with_detail("path", path)
}

fn front_matter_error(page: &Page, e: frontmatter::FrontMatterError) -> CmdError {
    match e {
        frontmatter::FrontMatterError::TooLarge => front_matter_too_large(&page.path),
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

/// The text of an adopted file after its first write: a front matter with the derived `id` and the
/// `title` (the file stem unless the file has one), then `key`, on top of the body bytes, which
/// stay as they are (file-format §2.1, ADR 0015). Never `created`, which is not known. Everything
/// but `key` is the same on every clone, so that Git can merge two first writes.
fn first_write(ctx: &Ctx<'_>, page: &Page, text: &str, kind: Adopted, key: &str, value: Option<&str>) -> Result<String, CmdError> {
    let fail = |e| front_matter_error(page, e);
    if kind == Adopted::Folder
        && let Some(error) = barred(ctx, page, &folded_names(ctx, page.folder())?)
    {
        return Err(error);
    }
    // Whatever the scan of the head said: never a second front matter over one the file has.
    if kind == Adopted::NoFrontMatter && frontmatter::fence_state(text) != frontmatter::FenceState::Absent {
        return Err(unreadable(page));
    }
    let mut out = if matches!(kind, Adopted::NoFrontMatter | Adopted::Folder) {
        let (bom, rest) = if text.starts_with('\u{FEFF}') { ("\u{FEFF}", text.get('\u{FEFF}'.len_utf8()..).unwrap_or("")) } else { ("", text) };
        let crlf = rest.contains("\r\n") && !rest.replace("\r\n", "").contains('\n');
        let eol = if crlf { "\r\n" } else { "\n" };
        format!("{bom}---{eol}---{eol}{rest}")
    } else {
        text.to_string()
    };
    out = frontmatter::set_key(&out, "id", Some(&page.id.to_string())).map_err(fail)?;
    if key != "title" && !frontmatter::read_entries(&out).map_err(fail)?.iter().any(|e| e.key == "title") {
        let title = frontmatter::scalar(page.meta.title.as_deref().unwrap_or(""));
        out = frontmatter::set_key(&out, "title", Some(&title)).map_err(fail)?;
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

/// Stages the keys of the neighbours that had to get one of their own (`rewrites`, by place in
/// `siblings`) and returns their ids: the `updatedOrder` of a result.
pub(super) fn stage_rewrites(ctx: &mut Ctx<'_>, siblings: &[&Page], rewrites: &[(usize, String)]) -> Result<Vec<String>, CmdError> {
    let mut updated = Vec::with_capacity(rewrites.len());
    for (i, key) in rewrites {
        let Some(sibling) = siblings.get(*i) else { continue };
        let (text, _) = read_text(ctx, sibling)?;
        stage_key(ctx, sibling, &text, "order", Some(&frontmatter::scalar(key)))?;
        updated.push(sibling.id.to_string());
    }
    Ok(updated)
}

/// The `icon` parameter as it is written, when one is given.
fn icon_param(p: &Map<String, Value>) -> Result<Option<String>, CmdError> {
    p.get("icon").and_then(Value::as_str).map(|i| emoji::as_icon(i).ok_or_else(|| invalid("icon", NOT_AN_EMOJI))).transpose()
}

fn create(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let title = title_param(p)?;
    let icon = icon_param(p)?;
    let (parent_ref, after_ref) = (id_param(p, "parent")?, id_param(p, "after")?);
    let (given, body) = frontmatter::split_front_matter(p.get("markdown").and_then(Value::as_str).unwrap_or(""));
    let dropped = given.is_some();
    // SPEC §5.1.13: of a front matter in `markdown` only `title` and `icon` count, and explicit
    // parameters win. A value that would not be valid as a parameter is ignored.
    let given = given.unwrap_or_default();
    let title = if p.contains_key("title") { title } else { given.title.filter(|t| usable_title(t)).unwrap_or(title) };
    let icon_dropped = icon.is_none() && given.icon.as_deref().is_some_and(|i| emoji::as_icon(i).is_none());
    let icon = icon.or_else(|| given.icon.as_deref().and_then(emoji::as_icon));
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
    // The siblings that may get a key of their own to make room, and which ones do.
    let mut siblings: Vec<&Page> = Vec::new();
    let mut rewrites: Vec<(usize, String)> = Vec::new();
    let key = match after {
        Some(af) => {
            // Exactly after the one named, as `page.move` places (file-format §4.3).
            let names = folded_names(ctx, &dir)?;
            if let Some(error) = barred(ctx, af, &names) {
                return Err(error);
            }
            siblings = tree.shown_in(&dir).into_iter().filter(|s| barred(ctx, s, &names).is_none()).collect();
            let at = siblings.iter().position(|s| s.path == af.path).map(|i| i + 1).ok_or_else(CmdError::internal)?;
            let keys: Vec<Option<&str>> = siblings.iter().map(|s| s.key()).collect();
            let placed = order::place(&keys, at).ok_or_else(unsupported_order)?;
            rewrites = placed.rewrites;
            if rewrites.len() >= OPS_MAX {
                return Err(CmdError::new(ErrorCode::Io, "too many files for one transaction").with_detail("reason", "too_many_files"));
            }
            placed.key
        }
        None => order::after_all(tree.in_folder(&dir).iter().filter_map(|s| s.meta.order.as_deref())).ok_or_else(unsupported_order)?,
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
    let updated_order = stage_rewrites(ctx, &siblings, &rewrites)?;
    let mut result = json!({ "page": id.to_string(), "rev": rev_of(text.as_bytes()), "path": path });
    if !updated_order.is_empty()
        && let Some(o) = result.as_object_mut()
    {
        o.insert("updatedOrder".to_string(), json!(updated_order));
    }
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
    let icon = icon_param(p)?;
    let given = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&given, "page")?;
    let page = tree.live(id, Some("page"))?;
    let (text, current) = read_expected(ctx, page, p)?;
    // Nothing to write when the page already has that icon, or has no `icon` line to remove.
    let has = frontmatter::read_entries(&text).is_ok_and(|e| e.iter().any(|e| e.key == "icon"));
    let same = match icon.as_deref() {
        Some(i) => frontmatter::read_meta(&text).ok().and_then(|m| m.icon).is_some_and(|have| have == i),
        None => !has && page.unreadable().is_none(),
    };
    let rev = if same { current } else { stage_key(ctx, page, &text, "icon", icon.as_deref().map(frontmatter::scalar).as_deref())? };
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
    if same {
        return Ok(json!({ "page": id.to_string(), "rev": current, "updatedMentions": [] }));
    }
    let mentions = super::link::retitle_mentions(ctx, &tree, page, &text, &title)?;
    let text = mentions.own.as_deref().unwrap_or(&text);
    let rev = stage_key(ctx, page, text, "title", Some(&frontmatter::scalar(&title)))?;
    let mut result = json!({ "page": id.to_string(), "rev": rev, "updatedMentions": mentions.updated });
    if !mentions.notices.is_empty()
        && let Some(o) = result.as_object_mut()
    {
        o.insert("notices".to_string(), Value::Array(mentions.notices));
    }
    Ok(result)
}

fn invalid_text(line: usize, what: &str) -> CmdError {
    CmdError::invalid(Some("text"), format!("text, line {line}: {what}; nothing was written")).with_detail("line", line as u64)
}

/// Checks the front matter of `text`, a new content of `page`, and returns how the page stands
/// with it: `None` when the text carries its id, else what the first write has to add
/// (file-format §4.1). A page that has an id of its own keeps it.
fn check_front_matter(tree: &Tree, page: &Page, text: &str) -> Result<(Id, Option<Adopted>), CmdError> {
    let own = page.adopted.is_none();
    let id_missing = || invalid_text(1, "the front matter must keep the id of this page");
    match frontmatter::fence_state(text) {
        frontmatter::FenceState::Absent if own => return Err(id_missing()),
        frontmatter::FenceState::Absent => return Ok((page.id, Some(Adopted::NoFrontMatter))),
        frontmatter::FenceState::TooLarge => {
            return Err(invalid_text(1, "the front matter is over 64 KiB or 1,000 keys").with_detail("reason", "frontMatterTooLarge"));
        }
        frontmatter::FenceState::Unreadable => return Err(invalid_text(frontmatter::error_line(text), "the front matter cannot be read")),
        frontmatter::FenceState::Closed => {}
    }
    let Some(line) = frontmatter::key_line(text, "id") else {
        return if own { Err(id_missing()) } else { Ok((page.id, Some(Adopted::NoId))) };
    };
    // The whole entry, read as the scan reads it: more than a scalar there is no id.
    let entries = frontmatter::read_entries(text).ok().unwrap_or_default();
    let given = entries.iter().find(|e| e.key == "id").and_then(|e| match &e.value {
        frontmatter::Value::Scalar(s) => Id::parse(s).ok(),
        _ => None,
    });
    let Some(given) = given else { return Err(invalid_text(line, "the id is not an id")) };
    if given == page.id {
        return Ok((given, None));
    }
    // While a front matter cannot be read the page goes by an id derived from its path, so the
    // id the repaired file holds is its own, unless another page has it.
    if page.unreadable().is_some() && tree.find(given).is_empty() {
        return Ok((given, None));
    }
    Err(invalid_text(line, "the id is not the id of this page"))
}

/// `page.setMarkdown`: the whole file is replaced (commands.md §3). It is the only command that
/// writes a file with conflict markers: while some remain the page stays conflicted; once none is
/// left the text must parse and keep the id.
fn set_markdown(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let given = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&given, "page")?;
    let found = tree.one(id, Some("page"))?;
    let (old, bytes) = read_source(ctx, found)?;
    let was_marked = frontmatter::has_conflict_markers(&old);
    // A conflicted page is repaired wherever it is, the trash included.
    let page = if was_marked { found } else { tree.live(id, Some("page"))? };
    // Over the limit only a part is shown: writing from it would lose the rest.
    if bytes.len() > PAGE_FILE_MAX {
        return Err(page_too_large(page));
    }
    let current = rev_of(&bytes);
    let want = p.get("expectedRev").and_then(Value::as_str).unwrap_or("");
    if want != current {
        return Err(CmdError::new(ErrorCode::Conflict, format!("{} changed since revision {want}; nothing was written", page.path))
            .with_detail("currentRev", current)
            .with_detail("path", page.path.as_str()));
    }
    let new = p.get("text").and_then(Value::as_str).unwrap_or("");
    // A page `page.create` made at its limit is over 10 MiB with its front matter: it can be saved.
    let most = if bytes.len() > PAGE_MAX { PAGE_FILE_MAX } else { PAGE_MAX };
    if new.len() > most {
        return Err(invalid("text", &format!("longer than {most} bytes")).with_detail("param", "text").with_detail("limit", most as u64));
    }
    if new == old {
        return Ok(json!({ "page": id.to_string(), "rev": current, "conflicted": was_marked }));
    }
    if page.adopted == Some(Adopted::Folder)
        && let Some(error) = barred(ctx, page, &folded_names(ctx, page.folder())?)
    {
        return Err(error);
    }
    if frontmatter::has_conflict_markers(new) {
        ctx.write(&page.path, new.as_bytes());
        let workspace_id = ctx.session().workspace().map(|w| w.manifest().id_text.clone());
        let now = identify(new.as_bytes(), &page.path, workspace_id.as_deref()).map_or(id, |f| f.0);
        // The text must not take the id of another page: that would make both conflicted.
        let held = if was_marked { conflict_ids(&old) } else { Vec::new() };
        let taken =
            conflict_ids(new).into_iter().chain([now]).any(|x| x != id && !held.contains(&x) && tree.find(x).iter().any(|p| p.path != page.path));
        if taken {
            return Err(invalid_text(frontmatter::key_line(new, "id").unwrap_or(1), "the id is the id of another page"));
        }
        return Ok(json!({ "page": now.to_string(), "rev": rev_of(new.as_bytes()), "conflicted": true }));
    }
    let (new_id, adopted) = check_front_matter(&tree, page, new)?;
    // A long title written by another tool may stay; a command writes none.
    let title_of = |text: &str| frontmatter::read_meta(text).ok().and_then(|m| m.title);
    if let Some(title) = title_of(new).filter(|t| t.chars().count() > TITLE_MAX)
        && title_of(&old) != Some(title)
    {
        return Err(invalid_text(frontmatter::key_line(new, "title").unwrap_or(1), "the title is over 1,000 characters"));
    }
    // A conflict on the `id` line is settled with one of the two ids, not a third.
    let sides = if was_marked { conflict_ids(&old) } else { Vec::new() };
    if sides.len() > 1 && (adopted.is_some() || !sides.contains(&new_id)) {
        return Err(invalid_text(frontmatter::key_line(new, "id").unwrap_or(1), "the id must be one of the two the conflict holds"));
    }
    let text = match adopted {
        None => new.to_string(),
        Some(kind) => {
            let target = Page { adopted: Some(kind), ..page.clone() };
            keyed_text(ctx, &target, new, "id", Some(&new_id.to_string()))?
        }
    };
    ctx.write(&page.path, text.as_bytes());
    Ok(json!({ "page": new_id.to_string(), "rev": rev_of(text.as_bytes()), "conflicted": false }))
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
fn remove_subtrees(ctx: &mut Ctx<'_>, tree: &Tree, roots: &[&Page]) -> Result<(Vec<String>, Vec<String>), CmdError> {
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
    let attachments = remove_unnamed(ctx, &files)?;
    Ok((ids, attachments))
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
            // A folder without its page has no file: there is no copy to name.
            let copy =
                *found.iter().find(|c| c.path == path && c.adopted != Some(Adopted::Folder)).ok_or_else(|| invalid("path", "not a copy of page"))?;
            // Of a duplicated id only that file goes: what lies below it may exist nowhere else.
            // On any other page the trash rule holds.
            if found.len() == 1 && !copy.is_trashed() {
                return Err(CmdError::disabled("page.delete", "not_trashed"));
            }
            if found.len() > 1 {
                ctx.remove(&copy.path);
                return Ok(json!({ "deleted": [id.to_string()], "removedAttachments": [] }));
            }
            copy
        }
        None => {
            let page = tree.one(id, Some("page"))?;
            if !page.is_trashed() {
                return Err(CmdError::disabled("page.delete", "not_trashed"));
            }
            page
        }
    };
    let (deleted, attachments) = remove_subtrees(ctx, &tree, &[page])?;
    Ok(json!({ "deleted": deleted, "removedAttachments": attachments }))
}

fn empty_trash(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    let tree = scan(ctx)?;
    // The outermost trashed pages: what lies below them goes with them.
    let roots: Vec<&Page> = tree.pages.iter().filter(|pg| pg.is_trashed() && !tree.ancestors(pg).iter().any(|a| a.is_trashed())).collect();
    let (deleted, attachments) = remove_subtrees(ctx, &tree, &roots)?;
    Ok(json!({ "deleted": deleted, "removedAttachments": attachments }))
}

pub(crate) fn specs() -> [CommandSpec; 8] {
    let spec = |id, label, location, params, run| CommandSpec { id, label, location, shortcut: None, params, mutates: true, enabled, run };
    [
        CommandSpec {
            shortcut: Some("Mod+N"),
            ..spec("page.create", "New page", "Page › New page", ParamsSchema(&CREATE_FIELDS), Handler::Apply(create))
        },
        spec("page.rename", "Rename page", "Page › Rename", ParamsSchema(&RENAME_FIELDS), Handler::Apply(rename)),
        spec("page.setIcon", "Set page icon", "Page › Icon", ParamsSchema(&SET_ICON_FIELDS), Handler::Apply(set_icon)),
        spec("page.setMarkdown", "Set page Markdown", "Page › Source", ParamsSchema(&SET_MARKDOWN_FIELDS), Handler::Apply(set_markdown)),
        spec("page.trash", "Move page to trash", "Page › Move to trash", ParamsSchema(&PAGE_FIELD), Handler::Apply(trash)),
        spec("page.restore", "Restore page", "Trash › Restore", ParamsSchema(&PAGE_FIELD), Handler::Apply(restore)),
        spec("page.delete", "Delete page permanently", "Trash › Delete permanently", ParamsSchema(&DELETE_FIELDS), Handler::Apply(delete)),
        spec("page.emptyTrash", "Empty trash", "Trash › Empty trash", ParamsSchema::NONE, Handler::Apply(empty_trash)),
    ]
}
