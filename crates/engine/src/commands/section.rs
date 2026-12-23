//! Sections of a page: what a heading and the text under it cover, and `section.replace`
//! (commands.md §3 and §4, US-L1-12).
//!
//! A section runs from its heading to the next top-level heading or toggle heading of the same or
//! a higher level.
//! `section.replace` splices the file text, so every byte outside the replaced lines stays as it is.

use std::ops::Range;

use notecraft_md::{Heading, headings, marks};
use serde_json::{Map, Value, json};

use super::block::{Open, final_text, open_param};
use super::page::{invalid, rev_of};
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// A page after the replacement, in bytes (the page file limit, file-format §10), front matter
/// included.
const PAGE_MAX: usize = 10 << 20;
/// Most candidates an ambiguous heading lists.
const CANDIDATES_MAX: usize = 50;
/// A heading text parameter, in characters.
pub(super) const HEADING_MAX: usize = 100_000;

static REPLACE_FIELDS: [Field; 6] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "heading", kind: Kind::String { max_len: HEADING_MAX }, required: false, description: "the heading's plain text, exactly" },
    Field {
        name: "headingIndex",
        kind: Kind::Integer { min: 0, max: 1 << 40 },
        required: false,
        description: "instead of heading: its place among the headings, from 0",
    },
    Field {
        name: "markdown",
        kind: Kind::Text { max_bytes: PAGE_MAX },
        required: true,
        description: "the new content; it replaces the heading too when it starts with a heading of the same level",
    },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
    Field { name: "createIfMissing", kind: Kind::Bool, required: false, description: "not supported yet: a heading that is missing is not created" },
];

/// One section of a file text.
pub(super) struct Section {
    pub heading: Heading,
    /// Where the next section of the same or a higher level starts, or the end of the file.
    limit: usize,
    /// Where the last line that is not blank ends (the line ending included).
    pub end: usize,
}

/// The lines of `text`, each with its ending: `\n`, `\r\n` or `\r`.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('\n').flat_map(|chunk| {
        // A `\r` ends a line of its own unless it belongs to the chunk's final `\r\n`.
        let body = chunk.strip_suffix("\r\n").map_or(chunk.len(), str::len);
        let mut start = 0;
        let mut cuts: Vec<usize> = chunk.get(..body).unwrap_or("").match_indices('\r').map(|(i, _)| i + 1).collect();
        cuts.push(chunk.len());
        cuts.into_iter().filter_map(move |end| {
            let line = chunk.get(start..end).filter(|l| !l.is_empty());
            start = end;
            line
        })
    })
}

/// The end of the last line of `text[from..to]` that is not blank; `from` when there is none.
fn content_end(text: &str, from: usize, to: usize) -> usize {
    let mut at = from;
    let mut end = from;
    for line in lines(text.get(from..to).unwrap_or("")) {
        at += line.len();
        if !line.trim().is_empty() {
            end = at;
        }
    }
    end
}

/// The sections of a file text, one per top-level heading, in order.
pub(super) fn sections(text: &str) -> Vec<Section> {
    let heads = marks(text);
    let mut limits = vec![text.len(); heads.len()];
    // The headings still open, by strictly rising level.
    let mut open: Vec<(usize, u8)> = Vec::new();
    for (i, h) in heads.iter().enumerate() {
        while let Some(&(j, level)) = open.last() {
            if level < h.level {
                break;
            }
            if let Some(limit) = limits.get_mut(j) {
                *limit = h.span.start;
            }
            open.pop();
        }
        open.push((i, h.level));
    }
    heads
        .into_iter()
        .zip(limits)
        .filter(|(heading, _)| !heading.toggle)
        .map(|(heading, limit)| {
            let end = content_end(text, heading.span.end, limit);
            Section { heading, limit, end }
        })
        .collect()
}

impl Section {
    /// The bytes from the heading to the last line that is not blank.
    pub fn range(&self) -> Range<usize> {
        self.heading.span.start..self.end
    }
}

/// The index of the section the parameters name, by the text in `name` or by `headingIndex`.
pub(super) fn find(list: &[Section], p: &Map<String, Value>, name: &str) -> Result<usize, CmdError> {
    let text = p.get(name).and_then(Value::as_str);
    let index = p.get("headingIndex").and_then(Value::as_u64);
    match (text, index) {
        (Some(_), Some(_)) => Err(invalid("headingIndex", &format!("give {name} or headingIndex, not both"))),
        (None, None) => Err(invalid(name, &format!("give {name} or headingIndex"))),
        (None, Some(i)) => usize::try_from(i).ok().filter(|i| *i < list.len()).ok_or_else(|| {
            CmdError::new(ErrorCode::NotFound, format!("the page has {} headings; headingIndex counts them from 0", list.len()))
                .with_detail("field", "headingIndex")
        }),
        (Some(text), None) => {
            let wanted = text.trim();
            let found: Vec<(usize, &Section)> = list.iter().enumerate().filter(|(_, s)| s.heading.text == wanted).collect();
            match found.as_slice() {
                [(i, _)] => Ok(*i),
                [] => Err(CmdError::new(ErrorCode::NotFound, "no heading of this page has that text").with_detail("field", name)),
                several => {
                    let candidates: Vec<Value> = several
                        .iter()
                        .take(CANDIDATES_MAX)
                        .map(|(i, s)| json!({ "headingIndex": i, "level": s.heading.level, "text": s.heading.text }))
                        .collect();
                    Err(invalid(name, &format!("{} headings have that text; choose one with headingIndex", several.len()))
                        .with_detail("candidates", Value::Array(candidates)))
                }
            }
        }
    }
}

/// `markdown` without blank lines around it, with `eol` line endings.
fn shaped(markdown: &str, eol: &str) -> String {
    let normal = markdown.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = normal.split('\n').collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let first = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(lines.len());
    lines.get(first..).unwrap_or(&[]).join(eol)
}

/// The file text with section `i` of `list` replaced by `markdown`, and the replaced byte range of
/// the old text.
fn splice(text: &str, list: &[Section], i: usize, markdown: &str) -> Result<(String, Range<usize>), CmdError> {
    let Some(s) = list.get(i) else { return Err(CmdError::internal()) };
    let head = text.get(s.heading.span.clone()).unwrap_or("");
    // The line ending of the heading; a heading at the very end has none, so the file's.
    let sample = if head.ends_with(['\n', '\r']) { head } else { text };
    let eol = if sample.contains("\r\n") {
        "\r\n"
    } else if sample.contains('\n') || !sample.contains('\r') {
        "\n"
    } else {
        "\r"
    };
    let body = shaped(markdown, eol);
    let head_end = s.heading.span.end;
    let whole = headings(&body).first().is_some_and(|h| h.span.start == 0 && h.level == s.heading.level);
    // The blank lines between the heading and its content stay.
    let gap: usize = lines(text.get(head_end..s.end).unwrap_or("")).take_while(|l| l.trim().is_empty()).map(str::len).sum();
    let (range, mut new) = if whole {
        (s.range(), body)
    } else if s.end == head_end {
        // A heading with nothing under it: the content goes after one blank line.
        let lead = if body.is_empty() {
            String::new()
        } else if text.get(..head_end).unwrap_or("").ends_with(['\n', '\r']) {
            format!("{eol}{body}{eol}")
        } else {
            format!("{eol}{eol}{body}")
        };
        (head_end..head_end, lead)
    } else if body.is_empty() {
        (head_end..s.end, body)
    } else {
        (head_end + gap..s.end, body)
    };
    if !range.is_empty() && !new.is_empty() && text.get(..range.end).unwrap_or("").ends_with(['\n', '\r']) {
        new.push_str(eol);
    }
    // The text must still read as the same page around the section: the headings and toggle
    // headings before it, and every one after it, where they were. A blank line is added before or after the new text
    // when that is what keeps them apart; an open code fence or comment that would swallow them is
    // refused.
    let old = marks(text);
    let Some(own) = old.iter().position(|m| m.span.start == s.heading.span.start) else { return Err(CmdError::internal()) };
    for (lead, extra) in [("", ""), ("", eol), (eol, ""), (eol, eol)] {
        let mut out = String::with_capacity(text.len() + new.len() + 6);
        out.push_str(text.get(..range.start).unwrap_or(""));
        out.push_str(lead);
        // A replacement heading starts where the old one did, after the added line.
        let at = out.len();
        out.push_str(&new);
        out.push_str(extra);
        let shift = out.len();
        out.push_str(text.get(range.end..).unwrap_or(""));
        if out.len() > PAGE_MAX {
            return Err(invalid("markdown", "the page would be larger than 10 MiB")
                .with_detail("param", "markdown")
                .with_detail("limit", PAGE_MAX as u64));
        }
        if keeps(&marks(&out), &old, own, whole.then_some(at), s.limit, shift + (s.limit - range.end.min(s.limit))) {
            return Ok((out, range));
        }
    }
    Err(invalid("markdown", "this Markdown would change how the rest of the page reads (an unclosed code block, comment or toggle?)")
        .with_detail("reason", "unclosedBlock"))
}

/// Whether the marks of the new text agree with the old ones outside the section of mark `own`:
/// those before it unchanged, its own too unless replaced (`replaced`: where the new one must
/// start), and those from `limit` on now from `new_limit` on.
fn keeps(new: &[Heading], old: &[Heading], own: usize, replaced: Option<usize>, limit: usize, new_limit: usize) -> bool {
    let same = |n: &Heading, o: &Heading, at: usize| n.level == o.level && n.toggle == o.toggle && n.span.start == at;
    let before = if replaced.is_some() { own } else { own + 1 };
    let own_ok = replaced.is_none_or(|at| new.get(own).is_some_and(|n| !n.toggle && n.span.start == at));
    let head_ok = old.iter().take(before).enumerate().all(|(k, o)| new.get(k).is_some_and(|n| same(n, o, o.span.start)));
    let rest: Vec<&Heading> = old.iter().filter(|o| o.span.start >= limit).collect();
    let Some(from) = new.len().checked_sub(rest.len()) else { return false };
    let rest_ok = from >= before && rest.iter().zip(new.iter().skip(from)).all(|(o, n)| same(n, o, new_limit + (o.span.start - limit)));
    own_ok && head_ok && rest_ok
}

/// How many blocks of the page as read start inside `range` of the file text.
fn blocks_in(open: &Open, range: &Range<usize>) -> usize {
    open.doc.blocks().iter().filter(|b| range.contains(&b.span.start)).count()
}

fn replace(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let list = sections(&open.text);
    let create = p.get("createIfMissing").and_then(Value::as_bool) == Some(true);
    let i = find(&list, p, "heading").map_err(|e| {
        // Only a text that no heading has asks for a new section; a wrong index does not.
        if create && e.code == ErrorCode::NotFound && p.contains_key("heading") {
            CmdError::new(ErrorCode::Unsupported, "no heading of this page has that text, and creating a missing section is not supported yet")
                .with_detail("field", "createIfMissing")
                .with_detail("reason", "create_if_missing")
        } else {
            e
        }
    })?;
    let markdown = p.get("markdown").and_then(Value::as_str).unwrap_or("");
    let (new, range) = splice(&open.text, &list, i, markdown)?;
    let replaced = blocks_in(&open, &range);
    let rev = if new == open.text {
        rev_of(new.as_bytes())
    } else {
        open.text_after = Some(new);
        let new = final_text(ctx, &open)?;
        ctx.write(&open.page.path, new.as_bytes());
        rev_of(new.as_bytes())
    };
    Ok(json!({ "rev": rev, "replacedBlocks": replaced, "created": false }))
}

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

pub(crate) fn specs() -> [CommandSpec; 1] {
    [CommandSpec {
        id: "section.replace",
        label: "Replace section",
        location: "Page › Replace section",
        shortcut: None,
        params: ParamsSchema(&REPLACE_FIELDS),
        mutates: true,
        enabled,
        run: Handler::Apply(replace),
    }]
}
