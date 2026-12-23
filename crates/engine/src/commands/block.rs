//! `page.get`, `block.insert`, `block.setText`, `block.turnInto`, `block.delete`, `select.set` and
//! `text.insert`, `text.delete`, `text.splitBlock` (commands.md §3 and §4, US-L1-03, ADR 0019).
//!
//! A page is read as the file says it (ADR 0011); a command changes the blocks it names and the
//! file keeps every other block's bytes. Block ids are session ids: they live in the session's
//! block table by page version and are never written.

use notecraft_md::frontmatter;
use notecraft_md::{BlockKind, Document, TextBlock, TextError, TextKind};
use notecraft_model::Id;
use notecraft_store::digest;
use serde_json::{Map, Value, json};

use super::page::{invalid, keyed_text, read_text, required_id, rev_of, unreadable};
use super::section::{HEADING_MAX, find, sections};
use crate::blocks::{PAUSE_MS, STEP_CHARS, Selection, Typing, cluster_end, cluster_start, word_end, word_start};
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::pages::{Adopted, IdRef, Page, Tree, scan};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// Markdown of one block, in bytes (commands.md §1.0: any string).
const MARKDOWN_MAX: usize = 1 << 20;

static PAGE_GET_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field {
        name: "format",
        kind: Kind::Enum(&["markdown", "blocks", "outline"]),
        required: false,
        description: "markdown (default), blocks or outline (headings only)",
    },
    Field {
        name: "section",
        kind: Kind::String { max_len: HEADING_MAX },
        required: false,
        description: "only the section under the heading with this text",
    },
    Field {
        name: "headingIndex",
        kind: Kind::Integer { min: 0, max: 1 << 40 },
        required: false,
        description: "only the section under this heading, counted from 0",
    },
];
static PROPS_FIELDS: [Field; 6] = [
    Field { name: "level", kind: Kind::Integer { min: 1, max: 6 }, required: false, description: "heading level, 1 to 3" },
    Field { name: "checked", kind: Kind::Bool, required: false, description: "to-do state (a later story)" },
    Field { name: "language", kind: Kind::String { max_len: 64 }, required: false, description: "code language (a later story)" },
    Field { name: "kind", kind: Kind::String { max_len: 64 }, required: false, description: "callout kind (a later story)" },
    Field { name: "icon", kind: Kind::String { max_len: 32 }, required: false, description: "callout icon (a later story)" },
    Field { name: "caption", kind: Kind::String { max_len: 1000 }, required: false, description: "image caption (a later story)" },
];
static INSERT_FIELDS: [Field; 7] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field {
        name: "type",
        kind: Kind::String { max_len: 32 },
        required: true,
        description: "paragraph or heading (other types come in later stories)",
    },
    Field { name: "after", kind: Kind::Id, required: false, description: "the block to insert after; absent: at the end" },
    Field { name: "parent", kind: Kind::Id, required: false, description: "a parent block (nesting comes in a later story)" },
    Field { name: "markdown", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: false, description: "the inline Markdown text" },
    Field { name: "props", kind: Kind::Object(&PROPS_FIELDS), required: false, description: "level for a heading" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static SET_TEXT_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field { name: "markdown", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: true, description: "the inline Markdown text" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static TURN_FIELDS: [Field; 5] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field { name: "type", kind: Kind::String { max_len: 32 }, required: true, description: "paragraph or heading" },
    Field { name: "level", kind: Kind::Integer { min: 1, max: 6 }, required: false, description: "heading level, 1 to 3" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static BLOCK_FIELDS: [Field; 3] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static SELECT_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field { name: "from", kind: Kind::Integer { min: 0, max: 1 << 40 }, required: true, description: "start, in characters" },
    Field { name: "to", kind: Kind::Integer { min: 0, max: 1 << 40 }, required: true, description: "end, in characters (equal to from: a caret)" },
];
static INSERT_TEXT_FIELDS: [Field; 1] =
    [Field { name: "text", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: true, description: "the text, without line breaks" }];
static DELETE_TEXT_FIELDS: [Field; 2] = [
    Field { name: "direction", kind: Kind::Enum(&["backward", "forward"]), required: true, description: "backspace or delete" },
    Field { name: "unit", kind: Kind::Enum(&["char", "word"]), required: false, description: "a character (default) or a word" },
];

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

fn caret_enabled(s: &Session) -> Option<&'static str> {
    if !s.has_files() {
        Some("no_workspace")
    } else if s.selection().is_none() {
        Some("no_caret")
    } else {
        None
    }
}

fn no_caret(id: &str) -> CmdError {
    CmdError::disabled(id, "no_caret")
}

// ---- reading a page ----

/// A page's file read for block commands: the text, the parsed document and the block ids of the
/// body (the blocks after a front matter), parallel to the body blocks of the document.
pub(super) struct Open {
    pub page: Page,
    pub text: String,
    /// The text to write instead of the document's, for a command that splices the file itself.
    pub text_after: Option<String>,
    pub doc: Document,
    ids: Vec<Id>,
    /// 1 when the document starts with the front matter.
    off: usize,
}

impl Open {
    fn text_block(&self, i: usize) -> Option<TextBlock> {
        self.doc.text_block(self.off + i)
    }

    fn find(&self, p: &Map<String, Value>, field: &str) -> Result<usize, CmdError> {
        let gone = |what: String| CmdError::new(ErrorCode::NotFound, what).with_detail("field", field);
        match required_id(p, field)? {
            IdRef::Full(id) => self.ids.iter().position(|x| *x == id).ok_or_else(|| gone(format!("no block {id} on this page (block ids last for one session and one version of the page; a change made outside, or a very old version, gives new ids: read the page again with page.get)"))),
            IdRef::Short(s) => {
                let found: Vec<usize> = self.ids.iter().enumerate().filter(|(_, id)| id.ends_with_short(&s)).map(|(i, _)| i).collect();
                match found.as_slice() {
                    [one] => Ok(*one),
                    [] => Err(gone(format!("no block ending in {s} on this page"))),
                    _ => Err(invalid(field, "several blocks end like that; give more of the id")),
                }
            }
        }
    }

    fn set(&mut self, i: usize, kind: TextKind, text: &str, field: &str) -> Result<String, CmdError> {
        self.doc.set_text_block(self.off + i, kind, text).map_err(|e| text_error(e, field))
    }

    fn remove(&mut self, i: usize) {
        self.doc.remove_block(self.off + i);
        if i < self.ids.len() {
            self.ids.remove(i);
        }
    }
}

fn text_error(e: TextError, field: &str) -> CmdError {
    let message = match e {
        TextError::LineBreak => "a heading is one line",
        TextError::BlankLine => "a blank line would split this paragraph in two; make a new block instead",
        TextError::ReservedForm => "this text has the form the file keeps for an image, an attachment or an embedded view; it is not text",
        TextError::Unrepresentable => "this text cannot be written as a block: it would read back as something else",
    };
    invalid(field, message).with_detail("reason", e.reason())
}

/// The live (or, to read, any) page `id` of the tree.
fn locate(tree: &Tree, id: Id, write: bool) -> Result<Page, CmdError> {
    let page = if write { tree.live(id, Some("page"))? } else { tree.one(id, Some("page"))? };
    Ok(page.clone())
}

fn open_page(ctx: &Ctx<'_>, page: Page, write: bool) -> Result<Open, CmdError> {
    if write && matches!(page.adopted, Some(Adopted::Unreadable(_))) {
        return Err(unreadable(&page));
    }
    let (text, bytes) = read_text(ctx, &page)?;
    let doc = Document::parse(&text);
    let off = usize::from(doc.kind(0) == Some(BlockKind::FrontMatter));
    let n = doc.len().saturating_sub(off);
    let dg = digest(&bytes);
    let known = ctx.session().block_ids().borrow().get(&page.path, &dg).filter(|v| v.len() == n).cloned();
    let ids = match known {
        Some(v) => v,
        None => {
            let fresh = (0..n).map(|_| ctx.new_id()).collect::<Result<Vec<_>, _>>()?;
            ctx.session().block_ids().borrow_mut().put(&page.path, &dg, fresh.clone());
            fresh
        }
    };
    Ok(Open { page, text, text_after: None, doc, ids, off })
}

pub(super) fn open_param(ctx: &Ctx<'_>, p: &Map<String, Value>, write: bool) -> Result<Open, CmdError> {
    let r = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&r, "page")?;
    let open = open_page(ctx, locate(&tree, id, write)?, write)?;
    if let Some(want) = p.get("expectedRev").and_then(Value::as_str) {
        let current = rev_of(open.text.as_bytes());
        if want != current {
            return Err(CmdError::new(ErrorCode::Conflict, format!("{} changed since revision {want}", open.page.path))
                .with_detail("currentRev", current)
                .with_detail("path", open.page.path.as_str()));
        }
    }
    Ok(open)
}

/// The file text after the document's changes; an adopted file gets its front matter with its
/// first write (ADR 0015).
pub(super) fn final_text(ctx: &Ctx<'_>, open: &Open) -> Result<String, CmdError> {
    let body = open.text_after.clone().unwrap_or_else(|| open.doc.write());
    if body == open.text || open.page.adopted.is_none() {
        return Ok(body);
    }
    keyed_text(ctx, &open.page, &body, "id", Some(&open.page.id.to_string()))
}

/// Stages the page file and remembers the ids of its new version; returns the new `rev`.
fn stage(ctx: &mut Ctx<'_>, open: &Open) -> Result<String, CmdError> {
    let text = final_text(ctx, open)?;
    if text != open.text {
        ctx.write(&open.page.path, text.as_bytes());
    }
    ctx.session().block_ids().borrow_mut().put(&open.page.path, &digest(text.as_bytes()), open.ids.clone());
    Ok(rev_of(text.as_bytes()))
}

fn normal(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn count(s: &str) -> usize {
    s.chars().count()
}

/// Where a caret moves when the text it sits in is held as `held` instead of `asked`: only a
/// heading's trailing `#` is held with an escape, at its end. Every other escape lives in the
/// file only, so offsets are those of the typed text.
fn shifted(caret: usize, asked: usize, held: &str) -> usize {
    // Only a heading's trailing `#` is written with an escape that the model text lacks, at its end.
    let h = count(held);
    if h > asked && caret >= asked { caret + (h - asked) } else { caret }
}

fn set_selection(ctx: &Ctx<'_>, page: Id, block: Id, from: usize, to: usize) {
    ctx.session().edit_state().borrow_mut().selection = Some(Selection { page, block, from, to });
}

// ---- page.get ----

fn block_json(open: &Open, i: usize) -> Value {
    let id = open.ids.get(i).map(ToString::to_string);
    match open.text_block(i) {
        Some(TextBlock { kind: TextKind::Paragraph, text }) => json!({ "block": id, "type": "paragraph", "markdown": text }),
        Some(TextBlock { kind: TextKind::Heading(level), text }) => json!({ "block": id, "type": "heading", "level": level, "markdown": text }),
        None => {
            let raw = open.doc.block_text(open.off + i).unwrap_or("").trim_end_matches(['\r', '\n']);
            json!({ "block": id, "type": "raw", "markdown": raw })
        }
    }
}

fn page_get(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let r = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&r, "page")?;
    let page = locate(&tree, id, false)?;
    let parent = page.parent.and_then(|i| tree.pages.get(i)).map(|q| q.id.to_string());
    let open = open_page(ctx, page, false)?;
    let mut out = json!({
        "page": open.page.id.to_string(),
        "title": open.page.meta.title,
        "parent": parent,
        "order": open.page.meta.order,
        "icon": open.page.meta.icon,
        "created": open.page.meta.created,
        "trashed": tree.is_hidden(&open.page),
        "path": open.page.path,
        "rev": rev_of(open.text.as_bytes()),
    });
    let format = p.get("format").and_then(Value::as_str);
    let wanted = p.contains_key("section") || p.contains_key("headingIndex");
    if wanted && format == Some("outline") {
        return Err(invalid("format", "the outline is of the whole page; ask for a section or for the outline"));
    }
    let Some(o) = out.as_object_mut() else { return Err(CmdError::internal()) };
    let mut part = None;
    if wanted {
        let list = sections(&open.text);
        let i = find(&list, p, "section")?;
        if let Some(s) = list.get(i) {
            o.insert("heading".to_string(), json!(s.heading.text));
            o.insert("level".to_string(), json!(s.heading.level));
            o.insert("headingIndex".to_string(), json!(i));
            part = Some(s.range());
        }
    }
    match format {
        Some("outline") => {
            let list: Vec<Value> = sections(&open.text)
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let size = open.text.get(s.range()).map_or(0, |t| t.chars().count());
                    json!({ "level": s.heading.level, "text": s.heading.text, "headingIndex": i, "size": size })
                })
                .collect();
            o.insert("headings".to_string(), Value::Array(list));
        }
        Some("blocks") => {
            let inside = |i: usize| {
                let span = open.doc.blocks().get(open.off + i).map(|b| b.span.start);
                part.as_ref().is_none_or(|r| span.is_some_and(|at| r.contains(&at)))
            };
            let list: Vec<Value> = (0..open.ids.len()).filter(|i| inside(*i)).map(|i| block_json(&open, i)).collect();
            o.insert("blocks".to_string(), Value::Array(list));
        }
        _ => {
            let markdown = match part {
                Some(r) => open.text.get(r).unwrap_or(""),
                None => frontmatter::split_front_matter(&open.text).1,
            };
            o.insert("markdown".to_string(), json!(markdown));
        }
    }
    Ok(out)
}

// ---- block.* ----

fn unsupported_type(ty: &str) -> CmdError {
    let known = ["bulleted", "numbered", "todo", "quote", "callout", "code", "divider", "toggle", "image", "file", "table", "embed", "view"];
    if known.contains(&ty) {
        invalid("type", &format!("the {ty} block type comes in a later story; only paragraph and heading are available now"))
            .with_detail("reason", "unsupported")
            .with_detail("type", ty)
    } else {
        invalid("type", &format!("unknown block type {ty:?}")).with_detail("reason", "unknown_type")
    }
}

fn level_of(level: Option<u64>, field: &str) -> Result<u8, CmdError> {
    match level {
        Some(l @ 1..=3) => Ok(l as u8),
        Some(_) => Err(invalid(field, "a heading level is 1, 2 or 3")),
        None => Err(invalid(field, "a heading needs a level, 1 to 3")),
    }
}

fn kind_param(ty: &str, level: Option<u64>, field: &str) -> Result<TextKind, CmdError> {
    match ty {
        "paragraph" => {
            if level.is_some() {
                return Err(invalid(field, "a paragraph has no level"));
            }
            Ok(TextKind::Paragraph)
        }
        "heading" => Ok(TextKind::Heading(level_of(level, field)?)),
        other => Err(unsupported_type(other)),
    }
}

fn insert(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
    let props = p.get("props").and_then(Value::as_object);
    if let Some(props) = props
        && let Some(k) = props.keys().find(|k| *k != "level")
    {
        return Err(invalid(&format!("props.{k}"), "this property does not apply to a paragraph or heading").with_detail("reason", "unsupported"));
    }
    let kind = kind_param(ty, props.and_then(|o| o.get("level")).and_then(Value::as_u64), "props.level")?;
    if p.contains_key("parent") {
        return Err(invalid("parent", "blocks do not nest yet; nesting comes in a later story").with_detail("reason", "unsupported"));
    }
    let mut open = open_param(ctx, p, true)?;
    let at = match p.get("after") {
        Some(_) => open.find(p, "after")? + 1,
        None => open.ids.len(),
    };
    let text = normal(p.get("markdown").and_then(Value::as_str).unwrap_or(""));
    open.doc.insert_text_block(open.off + at, kind, &text).map_err(|e| text_error(e, "markdown"))?;
    let id = ctx.new_id()?;
    open.ids.insert(at, id);
    let rev = stage(ctx, &open)?;
    Ok(json!({ "block": id.to_string(), "rev": rev }))
}

fn set_text(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let cur = open.text_block(i).ok_or_else(|| invalid("block", "this block has no text (it is kept as it is)").with_detail("reason", "no_text"))?;
    let text = normal(p.get("markdown").and_then(Value::as_str).unwrap_or(""));
    if text != cur.text {
        open.set(i, cur.kind, &text, "markdown")?;
    }
    Ok(json!({ "rev": stage(ctx, &open)? }))
}

fn turn_into(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
    let kind = kind_param(ty, p.get("level").and_then(Value::as_u64), "level")?;
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let cur = open
        .text_block(i)
        .ok_or_else(|| invalid("block", "this block cannot be turned into text (it is kept as it is)").with_detail("reason", "incompatible"))?;
    if cur.kind != kind {
        open.set(i, kind, &cur.text, "block")?;
    }
    Ok(json!({ "rev": stage(ctx, &open)? }))
}

fn delete(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    open.remove(i);
    Ok(json!({ "rev": stage(ctx, &open)? }))
}

// ---- selection ----

fn offset(p: &Map<String, Value>, name: &str) -> Result<usize, CmdError> {
    let n = p.get(name).and_then(Value::as_u64).ok_or_else(|| invalid(name, "required"))?;
    usize::try_from(n).map_err(|_| invalid(name, "too large"))
}

fn select_set(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let (from, to) = (offset(p, "from")?, offset(p, "to")?);
    let open = open_param(ctx, p, false)?;
    let i = open.find(p, "block")?;
    let cur = open.text_block(i).ok_or_else(|| invalid("block", "this block has no text to select in").with_detail("reason", "no_text"))?;
    let len = count(&cur.text);
    if from > to {
        return Err(invalid("from", "from is after to"));
    }
    if to > len {
        return Err(invalid("to", &format!("the block has {len} characters")).with_detail("length", len as u64));
    }
    let Some(block) = open.ids.get(i).copied() else { return Err(invalid("block", "no such block")) };
    let sel = Selection { page: open.page.id, block, from, to };
    let mut state = ctx.session().edit_state().borrow_mut();
    if state.selection != Some(sel) {
        state.coalesce = None;
    }
    state.selection = Some(sel);
    Ok(json!({}))
}

/// The block under the selection, with its text as characters and the selection clamped to it.
struct Caret {
    open: Open,
    i: usize,
    block: Id,
    cur: TextBlock,
    chars: Vec<char>,
    from: usize,
    to: usize,
}

fn caret(ctx: &Ctx<'_>, command: &str) -> Result<Caret, CmdError> {
    let sel = ctx.session().selection().ok_or_else(|| no_caret(command))?;
    let tree = scan(ctx)?;
    let page = tree.live(sel.page, None).map_err(|_| no_caret(command))?.clone();
    let open = open_page(ctx, page, true)?;
    let i = open.ids.iter().position(|x| *x == sel.block).ok_or_else(|| no_caret(command))?;
    let cur = open.text_block(i).ok_or_else(|| no_caret(command))?;
    let chars: Vec<char> = cur.text.chars().collect();
    let (from, to) = (sel.from.min(chars.len()), sel.to.min(chars.len()));
    Ok(Caret { open, i, block: sel.block, cur, chars, from, to })
}

fn collect(chars: &[char]) -> String {
    chars.iter().collect()
}

/// `chars` with `[from, to)` replaced by `with`.
fn spliced(chars: &[char], from: usize, to: usize, with: &[char]) -> Vec<char> {
    let mut out: Vec<char> = chars.get(..from).unwrap_or(&[]).to_vec();
    out.extend_from_slice(with);
    out.extend_from_slice(chars.get(to..).unwrap_or(&[]));
    out
}

// ---- text.* ----

fn markdown_level(before: &[char]) -> Option<u8> {
    let s = collect(before);
    match s.as_str() {
        "#" => Some(1),
        "##" => Some(2),
        "###" => Some(3),
        _ => None,
    }
}

fn text_insert(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let typed = normal(p.get("text").and_then(Value::as_str).unwrap_or(""));
    if typed.contains(['\n', '\r']) {
        return Err(invalid("text", "typed text has no line break; Enter is text.splitBlock").with_detail("reason", "line_break"));
    }
    let mut c = caret(ctx, "text.insert")?;
    if typed.is_empty() && c.from == c.to {
        // Nothing typed, nothing selected: no write, no step, and the typing state stays.
        return Ok(json!({ "rev": rev_of(c.open.text.as_bytes()), "changed": false }));
    }
    let ins: Vec<char> = typed.chars().collect();
    let page = c.open.page.id;
    // One undo step with the previous typing?
    let (record, now) = (ctx.session().edit_state().borrow().coalesce, ctx.session().clock_ms());
    let word_break = ins.first().is_some_and(|ch| ch.is_whitespace());
    let merge = c.from == c.to
        && record.is_some_and(|r| {
            r.page == page
                && r.block == c.block
                && r.caret == c.from
                && now.saturating_sub(r.at_ms) <= PAUSE_MS
                && r.undo_len == ctx.session().undo_len()
                && !(r.chars >= STEP_CHARS && word_break)
        });
    let chars_in_step = record.filter(|_| merge).map_or(0, |r| r.chars) + ins.len();
    let new_chars = spliced(&c.chars, c.from, c.to, &ins);
    let new_text = collect(&new_chars);
    let asked = new_chars.len();
    let caret_at = c.from + ins.len();
    // A Markdown shortcut: `#`, `##` or `###` at the start of a paragraph, then a space.
    let level =
        if c.cur.kind == TextKind::Paragraph && typed == " " && c.from == c.to { markdown_level(c.chars.get(..c.from).unwrap_or(&[])) } else { None };
    if let Some(level) = level {
        c.open.set(c.i, TextKind::Paragraph, &new_text, "text")?;
        let mid = final_text(ctx, &c.open)?;
        ctx.set_mid(&c.open.page.path, mid.as_bytes());
        ctx.session().block_ids().borrow_mut().put(&c.open.page.path, &digest(mid.as_bytes()), c.open.ids.clone());
        let rest = collect(new_chars.get(caret_at..).unwrap_or(&[]));
        c.open.set(c.i, TextKind::Heading(level), &rest, "text")?;
        set_selection(ctx, page, c.block, 0, 0);
        ctx.set_typing(Typing { merge, page, block: c.block, chars: chars_in_step, caret: 0, converted: true });
        return Ok(json!({ "rev": stage(ctx, &c.open)?, "converted": "heading" }));
    }
    let held = c.open.set(c.i, c.cur.kind, &new_text, "text")?;
    let at = shifted(caret_at, asked, &held);
    set_selection(ctx, page, c.block, at, at);
    ctx.set_typing(Typing { merge, page, block: c.block, chars: chars_in_step, caret: at, converted: false });
    Ok(json!({ "rev": stage(ctx, &c.open)? }))
}

fn unchanged(ctx: &mut Ctx<'_>, c: &Caret) -> CmdResult {
    let rev = stage(ctx, &c.open)?;
    Ok(json!({ "rev": rev, "changed": false }))
}

fn join_text(into: TextKind, text: &str) -> String {
    if matches!(into, TextKind::Heading(_)) { text.replace('\n', " ") } else { text.to_string() }
}

fn text_delete(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let backward = p.get("direction").and_then(Value::as_str) == Some("backward");
    let by_word = p.get("unit").and_then(Value::as_str) == Some("word");
    let mut c = caret(ctx, "text.delete")?;
    let page = c.open.page.id;
    let len = c.chars.len();
    let range = if c.from != c.to {
        Some((c.from, c.to))
    } else if backward && c.from > 0 {
        Some((if by_word { word_start(&c.chars, c.from) } else { cluster_start(&c.chars, c.from) }, c.from))
    } else if !backward && c.from < len {
        Some((c.from, if by_word { word_end(&c.chars, c.from) } else { cluster_end(&c.chars, c.from) }))
    } else {
        None
    };
    if let Some((a, b)) = range {
        let new_chars = spliced(&c.chars, a, b, &[]);
        let held = c.open.set(c.i, c.cur.kind, &collect(&new_chars), "text")?;
        let at = shifted(a, new_chars.len(), &held);
        set_selection(ctx, page, c.block, at, at);
        return Ok(json!({ "rev": stage(ctx, &c.open)? }));
    }
    if backward {
        // At the start of the block.
        if let TextKind::Heading(_) = c.cur.kind {
            let held = c.open.set(c.i, TextKind::Paragraph, &c.cur.text, "text")?;
            let at = shifted(0, count(&c.cur.text), &held).min(count(&held));
            set_selection(ctx, page, c.block, at, at);
            return Ok(json!({ "rev": stage(ctx, &c.open)? }));
        }
        let Some(prev_i) = c.i.checked_sub(1) else { return unchanged(ctx, &c) };
        let Some(prev) = c.open.text_block(prev_i) else { return unchanged(ctx, &c) };
        let Some(prev_block) = c.open.ids.get(prev_i).copied() else { return unchanged(ctx, &c) };
        if prev.text.is_empty() {
            c.open.remove(prev_i);
            return Ok(json!({ "rev": stage(ctx, &c.open)? }));
        }
        let merged = format!("{}{}", prev.text, join_text(prev.kind, &c.cur.text));
        let held = c.open.set(prev_i, prev.kind, &merged, "text")?;
        c.open.remove(c.i);
        let at = shifted(count(&prev.text), count(&merged), &held).min(count(&held));
        set_selection(ctx, page, prev_block, at, at);
        return Ok(json!({ "rev": stage(ctx, &c.open)? }));
    }
    // At the end of the block: the next text block joins this one.
    let next_i = c.i + 1;
    let Some(next) = c.open.text_block(next_i) else { return unchanged(ctx, &c) };
    let merged = format!("{}{}", c.cur.text, join_text(c.cur.kind, &next.text));
    let held = c.open.set(c.i, c.cur.kind, &merged, "text")?;
    c.open.remove(next_i);
    let at = shifted(len, count(&merged), &held).min(count(&held));
    set_selection(ctx, page, c.block, at, at);
    Ok(json!({ "rev": stage(ctx, &c.open)? }))
}

fn split_block(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    let mut c = caret(ctx, "text.splitBlock")?;
    let page = c.open.page.id;
    let left = collect(c.chars.get(..c.from).unwrap_or(&[]));
    let right = collect(c.chars.get(c.to..).unwrap_or(&[]));
    c.open.set(c.i, c.cur.kind, &left, "text")?;
    let held = c.open.doc.insert_text_block(c.open.off + c.i + 1, TextKind::Paragraph, &right).map_err(|e| text_error(e, "text"))?;
    let id = ctx.new_id()?;
    c.open.ids.insert(c.i + 1, id);
    let at = shifted(0, count(&right), &held);
    set_selection(ctx, page, id, at, at);
    let rev = stage(ctx, &c.open)?;
    Ok(json!({ "block": id.to_string(), "rev": rev }))
}

pub(crate) fn specs() -> [CommandSpec; 9] {
    let spec = |id, label, location, shortcut, params, mutates, enabled, run| CommandSpec {
        id,
        label,
        location,
        shortcut,
        params: ParamsSchema(params),
        mutates,
        enabled,
        run: Handler::Apply(run),
    };
    [
        spec("page.get", "Get page", "Page › Get", None, &PAGE_GET_FIELDS, false, enabled, page_get),
        spec("block.insert", "Insert block", "Block › Insert", None, &INSERT_FIELDS, true, enabled, insert),
        spec("block.setText", "Set block text", "Block › Set text", None, &SET_TEXT_FIELDS, true, enabled, set_text),
        spec("block.turnInto", "Turn block into", "Block › Turn into", Some("Mod+/"), &TURN_FIELDS, true, enabled, turn_into),
        spec("block.delete", "Delete block", "Block › Delete", None, &BLOCK_FIELDS, true, enabled, delete),
        spec("select.set", "Set selection", "Edit › Select", None, &SELECT_FIELDS, false, enabled, select_set),
        spec("text.insert", "Insert text", "Edit › Insert text", None, &INSERT_TEXT_FIELDS, true, caret_enabled, text_insert),
        spec("text.delete", "Delete text", "Edit › Delete text", None, &DELETE_TEXT_FIELDS, true, caret_enabled, text_delete),
        spec("text.splitBlock", "Split block", "Edit › Split block", Some("Enter"), &[], true, caret_enabled, split_block),
    ]
}
