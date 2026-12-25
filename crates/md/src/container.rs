//! The block containers and leaves of US-L1-05 (file-format.md §4.5): quote, callout and toggle
//! hold Markdown of their own (the *inner* text, read with [`Document::parse_fragment`]); code
//! holds verbatim text. Writing goes over the old source when there is one, so that only the lines
//! that changed change. Whatever the model cannot hold exactly is not read (it stays a raw block).

use notecraft_model::emoji::is_single_emoji;
use std::collections::{HashMap, VecDeque};

use crate::text::has_long_line;
use crate::{BlockKind, Document, TextError};

/// The five callout kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub const ALL: [CalloutKind; 5] = [CalloutKind::Note, CalloutKind::Tip, CalloutKind::Important, CalloutKind::Warning, CalloutKind::Caution];

    /// The lower-case name commands use.
    pub fn name(self) -> &'static str {
        match self {
            CalloutKind::Note => "note",
            CalloutKind::Tip => "tip",
            CalloutKind::Important => "important",
            CalloutKind::Warning => "warning",
            CalloutKind::Caution => "caution",
        }
    }

    /// Any letter case.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name().eq_ignore_ascii_case(name))
    }

    fn marker(self) -> String {
        format!("[!{}]", self.name().to_ascii_uppercase())
    }
}

/// What surrounds the inner Markdown of a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wrap {
    Quote,
    /// Its emoji, when it has one, starts its first paragraph (file-format §4.5).
    Callout {
        kind: CalloutKind,
    },
    /// The title is one line of inline Markdown.
    Toggle {
        title: String,
    },
}

/// A container as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub wrap: Wrap,
    /// The Markdown inside, each line with the line ending it had.
    pub inner: String,
}

/// A code block: the info string and the text, lines separated by `\n`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub language: String,
    pub code: String,
}

/// The lines of `s`, each with its line ending (`\n` or `\r\n`).
fn lines(s: &str) -> Vec<&str> {
    s.split_inclusive('\n').collect()
}

/// A line without its ending, and the ending.
fn split_end(line: &str) -> (&str, &str) {
    let text = line.strip_suffix('\n').map_or(line, |t| t.strip_suffix('\r').unwrap_or(t));
    (text, line.get(text.len()..).unwrap_or(""))
}

fn lone_cr(s: &str) -> bool {
    s.replace("\r\n", "").contains('\r')
}

fn eol_of(src: &str) -> &'static str {
    if src.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Joins lines given as (text, ending): a line without an ending that is not the last one gets
/// `eol`, and the last one gets none.
fn joined(lines: Vec<(String, &str)>, eol: &str) -> String {
    let mut out = String::new();
    let count = lines.len();
    for (i, (text, end)) in lines.into_iter().enumerate() {
        out.push_str(&text);
        if i + 1 < count {
            out.push_str(if end.is_empty() { eol } else { end });
        }
    }
    out
}

/// Writes `new` (texts of inner lines) over `old` (inner texts, one for each line of `outer`).
/// Lines that did not change at the start and the end keep their bytes; a changed line keeps what
/// stood before its text where the count of changed lines is the same; else `prefix` is used.
fn splice<'a>(outer: &[&'a str], old: &[&str], new: &[&str], eol: &'a str, prefix: impl Fn(&str) -> String) -> Vec<(String, &'a str)> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let room = old.len().min(new.len()) - head;
    let tail = old.iter().rev().zip(new.iter().rev()).take(room).take_while(|(a, b)| a == b).count();
    let same_count = old.len() == new.len();
    let kept = |i: usize| outer.get(i).map(|l| split_end(l)).map(|(t, e)| (t.to_string(), e));
    let mut out = Vec::with_capacity(new.len());
    // A line that only changed place keeps what stood before its text there.
    let mut elsewhere: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (j, text) in old.iter().enumerate().take(old.len() - tail).skip(head).filter(|l| !l.1.is_empty()) {
        elsewhere.entry(text).or_default().push_back(j);
    }
    for (i, text) in new.iter().enumerate() {
        let from = if i < head {
            Some(i)
        } else if i + tail >= new.len() {
            Some(old.len() + i - new.len())
        } else {
            None
        };
        if let Some(line) = from.and_then(kept) {
            out.push(line);
            continue;
        }
        if let Some((line, _)) = elsewhere.get_mut(text).and_then(VecDeque::pop_front).and_then(kept) {
            let end = if same_count { outer.get(i).map_or(eol, |l| split_end(l).1) } else { eol };
            out.push((line, end));
            continue;
        }
        let indented = text.starts_with([' ', '\t']);
        let before = same_count
            .then(|| outer.get(i).zip(old.get(i)))
            .flatten()
            .and_then(|(o, t)| split_end(o).0.strip_suffix(t).filter(|p| !p.is_empty() && !t.is_empty()))
            // Without a space after the mark, the first blank of the text would be taken for it.
            .filter(|p| !indented || p.ends_with(' '));
        let written = match before {
            Some(p) if !text.is_empty() => format!("{p}{text}"),
            _ => prefix(text),
        };
        let end = if same_count { outer.get(i).map_or(eol, |l| split_end(l).1) } else { eol };
        out.push((written, end));
    }
    out
}

fn quote_prefixed(text: &str) -> String {
    if text.is_empty() { ">".to_string() } else { format!("> {text}") }
}

/// Whether the text of a quote line starts with a tab among its blanks: what it means then depends
/// on the column the line starts in.
fn tabbed(rest: &str) -> bool {
    let blanks = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    rest.get(..blanks).is_some_and(|b| b.contains('\t'))
}

/// The text of a quote line after its mark; `None` when the line is not one the model can hold.
fn unquote(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ');
    if line.len() - rest.len() > 3 {
        return None;
    }
    let rest = rest.strip_prefix('>')?;
    // A tab right after the mark would be another number of columns without it; one after the
    // space is kept when it reads the same (see `read_quote`).
    match rest.strip_prefix(' ') {
        Some(rest) => Some(rest),
        None => (!tabbed(rest)).then_some(rest),
    }
}

/// A line that is the first line of a callout: the kind, and the emoji of a callout written with it
/// on that line (read, and moved to the first paragraph at the callout's next change).
fn callout_mark(line: &str) -> Option<(CalloutKind, Option<&str>)> {
    let line = line.trim_end_matches([' ', '\t']);
    let inner = line.strip_prefix("[!")?;
    let close = inner.find(']')?;
    let kind = CalloutKind::from_name(inner.get(..close)?)?;
    let rest = inner.get(close + 1..)?;
    if rest.is_empty() {
        return Some((kind, None));
    }
    let icon = rest.strip_prefix(' ')?.trim_start_matches(' ');
    is_single_emoji(icon).then_some((kind, Some(icon)))
}

/// Whether a quote's first line would be taken for a callout mark, any backslashes before it
/// counted in.
fn marks_like(line: &str) -> bool {
    callout_mark(line.trim_start_matches('\\')).is_some()
}

fn read_quote(src: &str) -> Option<Container> {
    let all = lines(src);
    let mut texts: Vec<(&str, &str)> = all
        .iter()
        .map(|l| {
            let (t, end) = split_end(l);
            unquote(t).map(|t| (t, end))
        })
        .collect::<Option<_>>()?;
    let first = texts.first()?.0;
    let mut wrap = Wrap::Quote;
    let mut moved = None;
    if let Some((kind, emoji)) = callout_mark(first) {
        wrap = Wrap::Callout { kind };
        moved = emoji;
        texts.remove(0);
    } else if let Some(t) = first.strip_prefix('\\').filter(|t| marks_like(t))
        && let Some(line) = texts.first_mut()
    {
        line.0 = t;
    }
    let mut inner: String = texts.iter().map(|(t, e)| format!("{t}{e}")).collect();
    // A last line without text needs its line ending to be a line of the inner Markdown.
    if texts.last().is_some_and(|(t, e)| t.is_empty() && e.is_empty()) {
        inner.push_str(eol_of(src));
    }
    if texts.iter().any(|(t, _)| tabbed(t)) {
        // The lines of the quote, the mark line apart, must mean what they mean without the marks.
        let outer: String = all.iter().skip(all.len() - texts.len()).copied().collect();
        if !crate::same_inside(&outer, &inner) {
            return None;
        }
    }
    if let Some(emoji) = moved {
        inner = opened_with(emoji, inner, eol_of(src));
    }
    Some(Container { wrap, inner })
}

/// `inner` with `emoji` at the start of its first paragraph, a paragraph of its own where it starts
/// with something else.
fn opened_with(emoji: &str, mut inner: String, eol: &str) -> String {
    let doc = Document::parse_fragment(&inner);
    let first = doc.blocks().first().filter(|b| b.kind == BlockKind::Paragraph);
    let Some(span) = first.map(|b| b.span.clone()) else {
        let gap = if inner.is_empty() { "" } else { eol };
        return format!("{emoji} {eol}{gap}{inner}");
    };
    let written = inner.get(span.clone()).unwrap_or("");
    let at = span.start + written.len() - written.trim_start_matches([' ', '\t']).len();
    let taken = if written.trim() == "&nbsp;" { "&nbsp;".len() } else { 0 };
    inner.replace_range(at..at + taken, &format!("{emoji} "));
    inner
}

fn write_quote(wrap: &Wrap, inner: &str, old: Option<&str>) -> String {
    let eol = old.map_or("\n", eol_of);
    let mut new: Vec<String> = lines(inner).iter().map(|l| split_end(l).0.to_string()).collect();
    if *wrap == Wrap::Quote {
        if let Some(first) = new.first_mut().filter(|f| marks_like(f)) {
            first.insert(0, '\\');
        }
        if new.is_empty() {
            new.push(String::new());
        }
    }
    let new: Vec<&str> = new.iter().map(String::as_str).collect();
    // The old lines, the mark line apart, and their texts.
    let old = old.filter(|o| read_quote(o).is_some());
    let mut outer: Vec<&str> = old.map(lines).unwrap_or_default();
    let mark = outer.first().filter(|l| unquote(split_end(l).0).is_some_and(|t| callout_mark(t).is_some())).copied();
    if mark.is_some() {
        outer.remove(0);
    }
    let texts: Vec<&str> = outer.iter().filter_map(|l| unquote(split_end(l).0)).collect();
    let mut out: Vec<(String, &str)> = Vec::with_capacity(new.len() + 1);
    if let Wrap::Callout { kind } = wrap {
        let plain = format!("> {}", kind.marker());
        let line = match mark.map(split_end) {
            Some((t, end)) => {
                // The same kind, alone on its line, keeps the line as it is written.
                let same = unquote(t).and_then(callout_mark) == Some((*kind, None));
                (if same { t.to_string() } else { plain }, end)
            }
            None => (plain, eol),
        };
        out.push(line);
    }
    out.extend(splice(&outer, &texts, &new, eol, quote_prefixed));
    joined(out, eol)
}

const OPEN: &str = "<details>";
const CLOSE: &str = "</details>";

/// The title between the summary tags, its three character references read.
fn read_title(line: &str) -> Option<String> {
    let inner = line.strip_prefix("<summary>")?.strip_suffix("</summary>")?;
    if inner.contains('<') {
        return None;
    }
    let mut out = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(at) = rest.find('&') {
        out.push_str(rest.get(..at)?);
        let tail = rest.get(at..)?;
        let named = [("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>')].into_iter().find(|(n, _)| tail.starts_with(n));
        match named {
            Some((n, c)) => {
                out.push(c);
                rest = tail.get(n.len()..)?;
            }
            // Another reference cannot be written back as it is.
            None if is_reference(tail) => return None,
            None => {
                out.push('&');
                rest = tail.get(1..)?;
            }
        }
    }
    out.push_str(rest);
    Some(out)
}

/// Whether `tail` starts with `&name;` or `&#number;`.
fn is_reference(tail: &str) -> bool {
    let body = tail.strip_prefix('&').unwrap_or("");
    let body = body.strip_prefix('#').unwrap_or(body);
    let name = body.len() - body.trim_start_matches(|c: char| c.is_ascii_alphanumeric()).len();
    name > 0 && body.get(name..).is_some_and(|r| r.starts_with(';'))
}

/// A title (or a part of one) as it is written between the summary tags.
pub(crate) fn summary_text(title: &str) -> String {
    let mut out = String::with_capacity(title.len() + 19);
    for (at, c) in title.char_indices() {
        match c {
            '<' => out.push_str("&lt;"),
            '&' if title.get(at..).is_some_and(is_reference) => out.push_str("&amp;"),
            c => out.push(c),
        }
    }
    out
}

fn summary_line(title: &str) -> String {
    format!("<summary>{}</summary>", summary_text(title))
}

/// The lines of a toggle: head (`<details>`, summary, blank), inner lines, tail (blank,
/// `</details>`); an empty toggle has one blank line.
fn toggle_parts<'a>(all: &'a [&'a str]) -> Option<(&'a [&'a str], &'a [&'a str], &'a [&'a str])> {
    let text = |i: usize| all.get(i).map(|l| split_end(l).0);
    let n = all.len();
    let blank = |i: usize| text(i).is_some_and(|t| t.trim().is_empty());
    let framed = n >= 4 && text(0) == Some(OPEN) && blank(2) && blank(n - 2) && text(n - 1) == Some(CLOSE);
    if !framed {
        return None;
    }
    let end = (n - 2).max(3);
    Some((all.get(..3)?, all.get(3..end)?, all.get(end..)?))
}

fn read_toggle(src: &str) -> Option<Container> {
    let all = lines(src);
    let (head, inner, _) = toggle_parts(&all)?;
    let title = read_title(split_end(head.get(1)?).0)?;
    Some(Container { wrap: Wrap::Toggle { title }, inner: inner.concat() })
}

fn write_toggle(title: &str, inner: &str, old: Option<&str>) -> String {
    let eol = old.map_or("\n", eol_of);
    let new: Vec<&str> = lines(inner).iter().map(|l| split_end(l).0).collect();
    let all = old.map(lines).unwrap_or_default();
    let parts = toggle_parts(&all);
    fn kept<'a>(l: &&'a str) -> (String, &'a str) {
        let (t, e) = split_end(l);
        (t.to_string(), e)
    }
    let mut out: Vec<(String, &str)> = Vec::with_capacity(new.len() + 5);
    match parts {
        Some((head, body, tail)) => {
            out.extend(head.iter().map(kept));
            if let Some(line) = out.get_mut(1).filter(|l| read_title(&l.0).as_deref() != Some(title)) {
                line.0 = summary_line(title);
            }
            let texts: Vec<&str> = body.iter().map(|l| split_end(l).0).collect();
            out.extend(splice(body, &texts, &new, eol, str::to_string));
            // An empty toggle had one blank line; with content it needs one on each side.
            if new.last().is_some_and(|t| !t.trim().is_empty()) && tail.len() < 2 {
                out.push((String::new(), eol));
            }
            // Content that was taken away takes its blank line with it.
            let skip = usize::from(new.is_empty() && !body.is_empty() && tail.len() > 1);
            out.extend(tail.iter().skip(skip).map(kept));
        }
        None => {
            out.extend([(OPEN.to_string(), eol), (summary_line(title), eol), (String::new(), eol)]);
            out.extend(new.iter().map(|t| (t.to_string(), eol)));
            if !new.is_empty() {
                out.push((String::new(), eol));
            }
            out.push((CLOSE.to_string(), eol));
        }
    }
    joined(out, eol)
}

/// The quote, callout or toggle that `src` (one block's source) is; `None` when the model cannot
/// hold it: lazy continuation lines, a tab after a quote mark, a lone CR, a `<details>` with other
/// attributes or with anything on the summary's line.
pub fn read_container(src: &str) -> Option<Container> {
    if lone_cr(src) || has_long_line(src) {
        return None;
    }
    if src.starts_with('<') { read_toggle(src) } else { read_quote(src) }
}

/// The source of a container (no final line ending) holding `inner`, written over `old` when that
/// was one.
pub fn write_container(wrap: &Wrap, inner: &str, old: Option<&str>) -> Result<String, TextError> {
    if lone_cr(inner) {
        return Err(TextError::Unrepresentable);
    }
    if has_long_line(inner) {
        return Err(TextError::LineTooLong);
    }
    let out = match wrap {
        Wrap::Toggle { title } => {
            if title.contains(['\n', '\r']) {
                return Err(TextError::LineBreak);
            }
            write_toggle(title, inner, old)
        }
        _ => write_quote(wrap, inner, old),
    };
    // What is written must be read as what was meant.
    let meant: Vec<&str> = lines(inner).iter().map(|l| split_end(l).0).collect();
    let read = read_container(&out).ok_or(TextError::Unrepresentable)?;
    let mut got: Vec<&str> = lines(&read.inner).iter().map(|l| split_end(l).0).collect();
    if got == [""] && meant.is_empty() {
        got.clear();
    }
    if read.wrap != *wrap || got != meant {
        return Err(TextError::Unrepresentable);
    }
    Ok(out)
}

/// The fence of an opening line: its indentation, character, length and info string.
fn fence_of(line: &str) -> Option<(usize, char, usize, &str)> {
    let rest = line.trim_start_matches(' ');
    let indent = line.len() - rest.len();
    let mark = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let after = rest.trim_start_matches(mark);
    let len = rest.len() - after.len();
    let info = after.trim_matches([' ', '\t']);
    (indent < 4 && len >= 3 && !(mark == '`' && info.contains('`'))).then_some((indent, mark, len, info))
}

fn closes(line: &str, mark: char, len: usize) -> bool {
    let rest = line.trim_start_matches(' ');
    let after = rest.trim_start_matches(mark);
    line.len() - rest.len() < 4 && rest.len() - after.len() >= len && after.trim_matches([' ', '\t']).is_empty()
}

/// `line` without up to `n` leading spaces.
fn unindent(line: &str, n: usize) -> &str {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    line.get(spaces.min(n)..).unwrap_or("")
}

/// The code block that `src` is: fenced with its closing fence, or indented by four spaces. `None`
/// for a fence left open, tab indentation or a lone CR.
pub fn read_code(src: &str) -> Option<Code> {
    if lone_cr(src) || has_long_line(src) {
        return None;
    }
    let texts: Vec<&str> = lines(src).iter().map(|l| split_end(l).0).collect();
    let first = texts.first()?;
    if let Some((indent, mark, len, info)) = fence_of(first) {
        let (last, body) = texts.get(1..)?.split_last()?;
        if !closes(last, mark, len) {
            return None;
        }
        let code: Vec<&str> = body.iter().map(|l| unindent(l, indent)).collect();
        return Some(Code { language: info.to_string(), code: code.join("\n") });
    }
    let code: Vec<&str> =
        texts.iter().map(|l| l.strip_prefix("    ").or_else(|| (l.trim_start_matches(' ').is_empty()).then_some(""))).collect::<Option<_>>()?;
    Some(Code { language: String::new(), code: code.join("\n") })
}

/// The longest run of `mark` in `text`.
fn longest_run(text: &str, mark: char) -> usize {
    text.split(|c| c != mark).map(str::len).max().unwrap_or(0)
}

/// The source of a code block (no final line ending), over `old` when that was one: the fence
/// stays when it still holds the content.
pub fn write_code(code: &Code, old: Option<&str>) -> Result<String, TextError> {
    let Code { language, code } = code;
    if code.contains('\r') || language.contains(|c: char| c.is_control()) || language.trim() != language {
        return Err(TextError::Unrepresentable);
    }
    if has_long_line(code) {
        return Err(TextError::LineTooLong);
    }
    let was = old.and_then(|o| {
        let all = lines(o);
        read_code(o)?;
        let (indent, mark, len, info) = fence_of(split_end(all.first()?).0)?;
        Some((all, indent, mark, len, info))
    });
    let eol = old.map_or("\n", eol_of);
    let mut mark = was.as_ref().map_or('`', |w| w.2);
    if mark == '`' && language.contains('`') {
        mark = '~';
    }
    let kept = was.as_ref().filter(|w| w.2 == mark).map_or(3, |w| w.3);
    let len = kept.max(longest_run(code, mark) + 1);
    let indent = was.as_ref().map_or(0, |w| w.1);
    let pad = " ".repeat(indent);
    let fence = format!("{pad}{}", mark.to_string().repeat(len));
    let new: Vec<&str> = if code.is_empty() { Vec::new() } else { code.split('\n').collect() };
    let prefix = |t: &str| if t.is_empty() { String::new() } else { format!("{pad}{t}") };
    let mut out: Vec<(String, &str)> = Vec::with_capacity(new.len() + 2);
    match &was {
        Some((all, _, old_mark, old_len, info)) => {
            let same = *old_mark == mark && *old_len == len;
            let (first, rest) = all.split_first().ok_or(TextError::Unrepresentable)?;
            let (last, body) = rest.split_last().ok_or(TextError::Unrepresentable)?;
            let (open, open_end) = split_end(first);
            out.push((if same && *info == language { open.to_string() } else { format!("{fence}{language}") }, open_end));
            let texts: Vec<&str> = body.iter().map(|l| unindent(split_end(l).0, indent)).collect();
            // A code of one empty line is read like an empty one; its line stays.
            let new = if new.is_empty() && texts == [""] { texts.clone() } else { new };
            out.extend(splice(body, &texts, &new, eol, prefix));
            let (close, close_end) = split_end(last);
            out.push((if same { close.to_string() } else { fence.clone() }, close_end));
        }
        None => {
            out.push((format!("{fence}{language}"), eol));
            out.extend(new.iter().map(|t| (prefix(t), eol)));
            out.push((fence.clone(), eol));
        }
    }
    let out = joined(out, eol);
    match read_code(&out) {
        Some(read) if read.language == *language && read.code == *code => Ok(out),
        _ => Err(TextError::Unrepresentable),
    }
}
