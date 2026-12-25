//! `attachment.add` (commands.md §3, US-L1-06): copies an image or a file into `attachments/` and
//! links it from a block of its own, as one undo step. And the attachments that go with the last
//! page that names them (file-format §7).

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::Path;

use notecraft_md::Media;
use notecraft_md::links::destinations;
use notecraft_model::{Id, slug};
use serde_json::{Map, Value, json};

use super::block::{insert_content, open_param};
use super::page::invalid;
use super::page_blocks::Content;
use super::tree::LINKS_MAX;
use crate::b64;
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::files::EntryKind;
use crate::linkpath;
use crate::pages::{ROOT, strip_md};
use crate::picture::{is_picture, read_picture};
use crate::registry::{CommandSpec, Handler};
use crate::roots;
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// Where attachments are, in the workspace.
pub(crate) const FOLDER: &str = "attachments";
/// The most bytes given as `data`, once decoded (commands.md §1.0).
const DATA_MAX: usize = 25 << 20;
/// A larger file is accepted, with a notice (file-format §7).
const LARGE: usize = 100 << 20;
/// The most bytes of a file copied: it is in memory while it is written, and for its undo.
const FILE_MAX: usize = 1 << 30;
/// The longest extension kept.
const EXTENSION_MAX: usize = 10;

static ADD_FIELDS: [Field; 7] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "after", kind: Kind::Id, required: false, description: "the block to put it after; absent: at the end of the page" },
    Field { name: "path", kind: Kind::String { max_len: 4096 }, required: false, description: "the file to copy; this or data" },
    Field {
        name: "data",
        kind: Kind::Text { max_bytes: 36 << 20 },
        required: false,
        description: "the bytes in base64, at most 25 MiB once decoded; this or path",
    },
    Field { name: "name", kind: Kind::String { max_len: 1000 }, required: false, description: "the file's name; default that of path" },
    Field { name: "kind", kind: Kind::Enum(&["image", "file"]), required: false, description: "default: what the first bytes say" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];

fn too_large(field: &str, limit: usize) -> CmdError {
    invalid(field, &format!("the file is over {} MiB", limit >> 20)).with_detail("reason", "tooLarge").with_detail("limit", limit as u64)
}

/// The bytes of the file at `given`: a file, inside the read root whatever links lead to it.
fn read_file(session: &Session, given: &str) -> Result<Vec<u8>, CmdError> {
    let path = Path::new(given);
    if let Some(r) = session.roots() {
        roots::confine(path, r.read())?;
    }
    let io = |e: &std::io::Error| CmdError::new(ErrorCode::Io, format!("the file cannot be read: {e}")).with_detail("path", given);
    let real = match fs::canonicalize(path) {
        Ok(real) => real,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(CmdError::new(ErrorCode::NotFound, "there is no such file").with_detail("field", "path").with_detail("path", given));
        }
        Err(e) => return Err(io(&e)),
    };
    // What the links lead to is what was checked, and what is read.
    if let Some(r) = session.roots()
        && !real.starts_with(r.read())
    {
        return Err(roots::outside(path));
    }
    if !fs::metadata(&real).map_err(|e| io(&e))?.is_file() {
        return Err(invalid("path", "not a file").with_detail("reason", "notAFile"));
    }
    let mut bytes = Vec::new();
    fs::File::open(&real).and_then(|f| f.take(FILE_MAX as u64 + 1).read_to_end(&mut bytes)).map_err(|e| io(&e))?;
    if bytes.len() > FILE_MAX { Err(too_large("path", FILE_MAX)) } else { Ok(bytes) }
}

/// The name an attachment gets after its short id: as a slug, its extension kept.
fn clean_name(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() && !e.is_empty() && e.len() <= EXTENSION_MAX && e.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            (stem, format!(".{}", e.to_ascii_lowercase()))
        }
        _ => (name, String::new()),
    };
    format!("{}{extension}", slug(stem))
}

/// Whether a file of this name is meant to be an image, though its bytes do not say so.
fn named_as_image(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| ["png", "jpg", "jpeg", "gif", "webp", "bmp"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// A path under `attachments/` that no file has.
fn free_path(ctx: &Ctx<'_>, id: Id, name: &str) -> Result<String, CmdError> {
    let taken = ctx.list(FOLDER)?;
    let short = notecraft_model::short_id(id, &|short| taken.iter().any(|e| e.name.starts_with(&format!("{short}-"))));
    Ok(format!("{FOLDER}/{short}-{name}"))
}

fn add(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let text = |name: &str| p.get(name).and_then(Value::as_str);
    let mut open = open_param(ctx, p, true)?;
    let bytes = match (text("path"), text("data")) {
        (Some(path), None) => read_file(ctx.session(), path)?,
        (None, Some(data)) => {
            if b64::decoded_len(data) > DATA_MAX + 2 {
                return Err(too_large("data", DATA_MAX));
            }
            let bytes = b64::decode(data).ok_or_else(|| invalid("data", "not base64").with_detail("reason", "base64"))?;
            if bytes.len() > DATA_MAX {
                return Err(too_large("data", DATA_MAX));
            }
            bytes
        }
        _ => return Err(invalid("path", "give the file as path or as data, one of them")),
    };
    let given = text("name").or_else(|| text("path").and_then(|p| p.rsplit(['/', '\\']).next())).map(str::trim).filter(|n| !n.is_empty());
    let image = match text("kind") {
        Some(kind) => kind == "image",
        None => is_picture(&bytes) || given.is_some_and(named_as_image),
    };
    let given = given.unwrap_or(if image { "image" } else { "file" });
    let path = free_path(ctx, ctx.new_id()?, &clean_name(given))?;
    let dest = linkpath::write(&linkpath::relative(linkpath::folder_of(&open.page.path), &path), true);
    // One line, without what hides or reorders text.
    let words: String = given.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let media = Media { image, text: words.split_whitespace().collect::<Vec<_>>().join(" "), dest, caption: String::new() };
    let (block, rev) = insert_content(ctx, p, &mut open, Content::Media(media), "name")?;
    let mut notices = Vec::new();
    if image && let Err(why) = read_picture(&bytes) {
        let message = format!("The image was added, but it cannot be displayed: {}", why.message());
        notices.push(json!({ "code": "image_unreadable", "message": message, "path": path }));
    }
    if bytes.len() > LARGE {
        notices.push(json!({ "code": "attachment_large", "message": "The file is over 100 MiB: it makes the workspace slow to sync", "path": path }));
    }
    ctx.write(&path, &bytes);
    let mut out = json!({ "block": block.to_string(), "attachment": path, "rev": rev });
    if !notices.is_empty()
        && let Some(o) = out.as_object_mut()
    {
        o.insert("notices".to_string(), Value::Array(notices));
    }
    Ok(out)
}

/// The attachments that the Markdown file at `path` holding `text` names.
fn named_in(path: &str, text: &str, out: &mut BTreeSet<String>) {
    for found in destinations(text, LINKS_MAX).unwrap_or_default() {
        let target = linkpath::parse(&found.dest).and_then(|d| linkpath::join(linkpath::folder_of(path), &d.path));
        out.extend(target.filter(|t| t.strip_prefix(FOLDER).is_some_and(|rest| rest.starts_with('/'))));
    }
}

/// The most folders and files looked through for a reference; past them every attachment stays.
const LOOKED_AT_MAX: usize = 200_000;

/// Removes the attachments named by the files `gone`, which are being removed, that no other file
/// under `pages/` names. In doubt, one stays: a file that cannot be read keeps them all, and any
/// mention of the name counts, in a trashed or conflicted page too.
pub(super) fn remove_unnamed(ctx: &mut Ctx<'_>, gone: &[String]) -> Result<Vec<String>, CmdError> {
    let mut named = BTreeSet::new();
    for path in gone.iter().filter(|p| strip_md(p).is_some()) {
        if let Some(bytes) = ctx.before(path)? {
            named_in(path, &String::from_utf8_lossy(&bytes), &mut named);
        }
    }
    let there: BTreeSet<String> = if named.is_empty() {
        BTreeSet::new()
    } else {
        ctx.list(FOLDER)?.into_iter().filter(|e| e.kind == EntryKind::File).map(|e| format!("{FOLDER}/{}", e.name)).collect()
    };
    let mut left: Vec<String> = named.into_iter().filter(|n| there.contains(n)).collect();
    let mut folders = vec![ROOT.to_string()];
    let mut seen = 0;
    while let Some(folder) = folders.pop() {
        if left.is_empty() {
            break;
        }
        for entry in ctx.list(&folder)? {
            seen += 1;
            let path = format!("{folder}/{}", entry.name);
            match entry.kind {
                _ if seen > LOOKED_AT_MAX => return Ok(Vec::new()),
                EntryKind::Dir => folders.push(path),
                EntryKind::File if !gone.contains(&path) => match ctx.peek(&path, usize::MAX) {
                    Ok(Some(bytes)) => {
                        let text = String::from_utf8_lossy(&bytes);
                        left.retain(|a| {
                            let name = a.rsplit('/').next().unwrap_or(a);
                            !text.contains(name) && !text.contains(&linkpath::write(name, true))
                        });
                    }
                    Ok(None) => {}
                    Err(_) => return Ok(Vec::new()),
                },
                _ => {}
            }
        }
    }
    for path in &left {
        ctx.remove(path);
    }
    Ok(left)
}

fn enabled(_: &Session) -> Option<&'static str> {
    None
}

pub(crate) fn specs() -> [CommandSpec; 1] {
    [CommandSpec {
        id: "attachment.add",
        label: "Add image or file",
        location: "Page › Add image or file",
        shortcut: None,
        params: ParamsSchema(&ADD_FIELDS),
        mutates: true,
        enabled,
        run: Handler::Apply(add),
    }]
}
