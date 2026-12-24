//! A minimal front-matter reader and line-level writer for the system keys of a page
//! (file-format §4.1: `id`, `title`, `order`, `icon`, `created`, `trashed`), ADR 0014.
//!
//! It is not a YAML parser. It finds the top-level `key: value` lines between the two `---`
//! fences, reads the six system keys when their value is a plain, single- or double-quoted
//! scalar, and changes the file one key at a time: the key's own lines are replaced, added at
//! their canonical place or removed, and every other byte (unknown keys, comments, the line
//! endings, the body) stays as it was. Everything is bounded: a front matter over 64 KiB is
//! refused (file-format §10). US-L1-11 extends this (lists, other values) in the same module.

/// The longest front matter read or written, in bytes (file-format §10).
pub const MAX_BYTES: usize = 64 * 1024;

/// The system keys in canonical order (file-format §4.1).
pub const SYSTEM_KEYS: [&str; 6] = ["id", "title", "order", "icon", "created", "trashed"];

/// Why a file's front matter cannot be used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FrontMatterError {
    /// The file has no front matter (file-format §4.0): it does not start with a `---` line, no
    /// closing line comes within the first 64 KiB, or what lies between is YAML that is not a
    /// mapping. The text is body.
    Missing,
    /// A front matter that is over 64 KiB (or over 1,000 keys): kept as it is, never rewritten.
    TooLarge,
    /// Between the fences is a mapping with a line that is not YAML: kept as it is, never rewritten.
    Unreadable,
}

impl std::fmt::Display for FrontMatterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrontMatterError::Missing => f.write_str("the file has no front matter"),
            FrontMatterError::TooLarge => f.write_str("the front matter is larger than 64 KiB"),
            FrontMatterError::Unreadable => f.write_str("the front matter is not readable"),
        }
    }
}

impl std::error::Error for FrontMatterError {}

/// The values of the system keys, unquoted. A key that is absent or whose value is not a scalar
/// this reader understands is `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub id: Option<String>,
    pub title: Option<String>,
    pub order: Option<String>,
    pub icon: Option<String>,
    pub created: Option<String>,
    pub trashed: Option<String>,
}

/// One line of the file: its text without the terminator, and the terminator.
struct Line<'a> {
    text: &'a str,
    eol: &'a str,
}

/// The front matter of a file, as lines.
struct Parsed<'a> {
    /// Lines between the fences.
    lines: Vec<Line<'a>>,
    /// Byte offset of each of `lines` in the file.
    starts: Vec<usize>,
    /// Byte offset of the first line after the opening fence (also where `lines` start).
    first: usize,
    /// Byte offset of the closing fence line.
    close: usize,
    /// The terminator of the opening fence.
    eol: &'a str,
}

fn split_line(s: &str) -> (&str, &str) {
    match s.find('\n') {
        Some(i) => {
            let (head, _) = s.split_at(i + 1);
            let text = head.strip_suffix("\r\n").or_else(|| head.strip_suffix('\n')).unwrap_or(head);
            (text, head.get(text.len()..).unwrap_or(""))
        }
        None => (s, ""),
    }
}

/// What the lines between two fences are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Nothing, or comments only, or a mapping.
    Mapping,
    /// YAML that is not a mapping (a paragraph, a list): not front matter.
    NotMapping,
    /// A mapping with a line that is neither a key, a continuation, a comment nor blank.
    Invalid,
}

/// Classifies the lines between two fences within the subset this reader understands.
fn shape(lines: &[Line<'_>]) -> Shape {
    let (mut keys, mut stray, mut content) = (false, false, false);
    for line in lines {
        let t = line.text;
        let body = t.trim();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        content = true;
        if key_of(t).is_some() {
            keys = true;
        } else if !keys || !continues(t) {
            // Before the first key anything is stray; after it, only a continuation is not.
            stray = true;
        }
    }
    match (keys, stray, content) {
        (true, false, _) | (false, _, false) => Shape::Mapping,
        (true, true, _) => Shape::Invalid,
        (false, _, true) => Shape::NotMapping,
    }
}

/// Whether the lines of an unclosed block read like a mapping in the bytes before `limit`
/// (file-format §4.0). The line that runs past it may be cut anywhere by whoever read only the
/// start of the file, so its looks count only when the lines before it say nothing.
fn reads_as_mapping(lines: &[Line<'_>], starts: &[usize], limit: usize) -> bool {
    let whole = lines.iter().zip(starts).take_while(|(l, at)| *at + l.text.len() + l.eol.len() <= limit).count();
    let (before, rest) = lines.split_at(whole);
    let says_something = |l: &Line<'_>| {
        let body = l.text.trim();
        !body.is_empty() && !body.starts_with('#')
    };
    if before.iter().any(says_something) {
        return shape(before) == Shape::Mapping;
    }
    rest.first().is_none_or(|l| !says_something(l) || key_of(l.text).is_some())
}

fn parse(text: &str) -> Result<Parsed<'_>, FrontMatterError> {
    let bom = if text.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
    let rest = text.get(bom..).unwrap_or("");
    let (open, eol) = split_line(rest);
    if open.trim_end() != "---" || eol.is_empty() {
        return Err(FrontMatterError::Missing);
    }
    let first = bom + open.len() + eol.len();
    let mut at = first;
    let mut lines = Vec::new();
    let mut starts = Vec::new();
    loop {
        let tail = text.get(at..).filter(|t| !t.is_empty());
        let Some(tail) = tail.filter(|_| at - bom <= MAX_BYTES) else {
            // No closing line in the first 64 KiB: not front matter, unless those 64 KiB read
            // like a mapping, which makes it an oversized one.
            // Also when nothing follows: what was read may be only the start of the file.
            let oversized = at - bom > MAX_BYTES && reads_as_mapping(&lines, &starts, bom + MAX_BYTES);
            return Err(if oversized { FrontMatterError::TooLarge } else { FrontMatterError::Missing });
        };
        let (line, line_eol) = split_line(tail);
        if line.trim_end() == "---" || line.trim_end() == "..." {
            return match shape(&lines) {
                Shape::Mapping => Ok(Parsed { lines, starts, first, close: at, eol }),
                Shape::NotMapping => Err(FrontMatterError::Missing),
                Shape::Invalid => Err(FrontMatterError::Unreadable),
            };
        }
        starts.push(at);
        lines.push(Line { text: line, eol: line_eol });
        at += line.len() + line_eol.len();
    }
}

/// The line of `text` (1-based) to point at when its front matter cannot be used: the first line
/// between the fences that is neither a key, a continuation, a comment nor blank; else line 1
/// (no front matter, no closing line, or over the limits).
pub fn error_line(text: &str) -> usize {
    let mut lines = text.strip_prefix('\u{FEFF}').unwrap_or(text).split_inclusive('\n').map(|l| split_line(l).0);
    if lines.next().map(str::trim_end) != Some("---") {
        return 1;
    }
    let (mut keys, mut stray) = (false, None);
    for (n, t) in lines.enumerate() {
        if t.trim_end() == "---" || t.trim_end() == "..." {
            return stray.unwrap_or(1);
        }
        let body = t.trim();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        if key_of(t).is_some() {
            keys = true;
        } else if stray.is_none() && (!keys || !continues(t)) {
            // The first line of the file is the fence: these start at line 2.
            stray = Some(n + 2);
        }
    }
    1
}

/// The line (1-based) on which the front matter sets `key`, if it does.
pub fn key_line(text: &str, key: &str) -> Option<usize> {
    let p = parse(text).ok()?;
    entry(&p, key).map(|r| r.start + 2)
}

/// The key of a top-level `key: value` line (plain or quoted key), if it is one.
fn key_of(line: &str) -> Option<&str> {
    let first = line.chars().next()?;
    if first.is_whitespace() || first == '#' || first == '-' {
        return None;
    }
    let colon = line.find(':')?;
    let (key, after) = (line.get(..colon)?, line.get(colon + 1..)?);
    if !(after.is_empty() || after.starts_with(' ') || after.starts_with('\t')) {
        return None;
    }
    let key = key.trim_end();
    let unquoted =
        key.strip_prefix('"').and_then(|k| k.strip_suffix('"')).or_else(|| key.strip_prefix('\'').and_then(|k| k.strip_suffix('\''))).unwrap_or(key);
    Some(unquoted)
}

/// Whether `line` continues the entry above it.
fn continues(line: &str) -> bool {
    line.starts_with(' ') || line.starts_with('\t') || line == "-" || line.starts_with("- ")
}

/// The index range of the lines of entry `key` (its line and its continuation lines).
fn entry(p: &Parsed<'_>, key: &str) -> Option<std::ops::Range<usize>> {
    let start = p.lines.iter().position(|l| key_of(l.text) == Some(key))?;
    Some(entry_from(p, start))
}

/// The index range of the lines of the entry that starts at line `start` (its line and its
/// continuation lines).
fn entry_from(p: &Parsed<'_>, start: usize) -> std::ops::Range<usize> {
    let mut end = start + 1;
    loop {
        if p.lines.get(end).is_some_and(|l| continues(l.text)) {
            end += 1;
            continue;
        }
        // A blank line belongs to the entry when the next non-blank line continues it.
        let mut next = end;
        while p.lines.get(next).is_some_and(|l| l.text.trim().is_empty()) {
            next += 1;
        }
        if next > end && p.lines.get(next).is_some_and(|l| continues(l.text)) {
            end = next + 1;
            continue;
        }
        break;
    }
    start..end
}

/// The value text after `key:` on the entry's first line, with a trailing comment of a plain
/// scalar removed.
fn scalar_text(line: &str) -> Option<String> {
    let colon = line.find(':')?;
    parse_scalar(line.get(colon + 1..)?, false)
}

/// A scalar: plain, single- or double-quoted. With `strict`, text after a closing quote that is
/// not a comment is refused. `None` for anything else (block scalars, flow collections, anchors,
/// tags, an unclosed quote).
fn parse_scalar(value: &str, strict: bool) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return Some(String::new());
    }
    if value.starts_with(['"', '\'']) {
        let (text, rest) = read_quoted(value)?;
        let rest = rest.trim();
        return if strict && !(rest.is_empty() || rest.starts_with('#')) { None } else { Some(text) };
    }
    if value.starts_with('#') {
        // Only a comment follows the colon.
        return Some(String::new());
    }
    if value.starts_with(['|', '>', '[', '{', '&', '*', '!']) {
        return None;
    }
    let cut = value.find(" #").unwrap_or(value.len());
    Some(value.get(..cut)?.trim_end().to_string())
}

/// A quoted scalar at the start of `s` and the text after its closing quote; `None` when it is
/// not closed or a double-quoted one has an escape this reader does not know.
fn read_quoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.chars();
    let quote = chars.next()?;
    let mut out = String::new();
    if quote == '\'' {
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.as_str().starts_with('\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    return Some((out, chars.as_str()));
                }
            } else {
                out.push(c);
            }
        }
        return None;
    }
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some((out, chars.as_str())),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '0' => out.push('\0'),
                'x' => out.push(hex(&mut chars, 2)?),
                'u' => out.push(hex(&mut chars, 4)?),
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

fn hex(chars: &mut std::str::Chars<'_>, n: usize) -> Option<char> {
    let mut v = 0u32;
    for _ in 0..n {
        v = v * 16 + chars.next()?.to_digit(16)?;
    }
    char::from_u32(v)
}

/// The most keys the reader returns; more is `TooLarge`.
pub const MAX_KEYS: usize = 1_000;
/// The longest list the reader returns; a longer one is kept as an unknown (`Raw`) value.
pub const MAX_LIST: usize = 1_000;

/// A value of the YAML subset this reader understands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// A plain, single- or double-quoted scalar, unquoted (an empty value is the empty string).
    Scalar(String),
    /// A flow (`[a, b]`) or block (`- a` lines) list of scalars.
    List(Vec<String>),
    /// Anything else (maps, nested lists, block scalars, anchors, over-long lists...): the lines
    /// are kept verbatim in the file and this reader gives no value.
    Raw,
}

/// One top-level key of the front matter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: Value,
}

/// What the head of a file holds, as far as front matter goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceState {
    /// No opening `---` line: the file has no front matter.
    Absent,
    /// An opening and a closing fence within the size limit.
    Closed,
    /// The closing fence is further than 64 KiB from the start, or the block has more than
    /// [`MAX_KEYS`] keys: the block cannot be parsed.
    TooLarge,
    /// Between the fences is a mapping with a line that is not YAML: the block cannot be parsed.
    Unreadable,
}

/// Whether `text` has a front matter (file-format §4.0), and if it does, whether it can be parsed
/// within the limits. A first `---` without a closing line, or with YAML that is not a mapping
/// after it, is `Absent`: it is a divider in the body.
pub fn fence_state(text: &str) -> FenceState {
    match parse(text) {
        // Over the key limit, the block cannot be parsed within the limits either (SPEC 5.1.11).
        Ok(_) => match read_entries(text) {
            Err(FrontMatterError::TooLarge) => FenceState::TooLarge,
            _ => FenceState::Closed,
        },
        Err(FrontMatterError::TooLarge) => FenceState::TooLarge,
        Err(FrontMatterError::Unreadable) => FenceState::Unreadable,
        Err(FrontMatterError::Missing) => FenceState::Absent,
    }
}

/// A flow list `[a, "b", 'c']` on one line; `None` when it is not one this reader reads.
fn flow_list(value: &str) -> Option<Vec<String>> {
    let mut rest = value.trim().strip_prefix('[')?;
    let mut items = Vec::new();
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix(']') {
            let after = after.trim();
            return (after.is_empty() || after.starts_with('#')).then_some(items);
        }
        if items.len() >= MAX_LIST {
            return None;
        }
        let (item, after) = if rest.starts_with(['"', '\'']) {
            read_quoted(rest)?
        } else {
            let end = rest.find([',', ']'])?;
            let (raw, after) = rest.split_at(end);
            let raw = raw.trim();
            if raw.is_empty() || raw.contains(['[', '{', '#']) || raw.starts_with(['|', '>', '&', '*', '!']) || raw.contains(": ") {
                return None;
            }
            (raw.to_string(), after)
        };
        items.push(item);
        rest = after.trim_start();
        match rest.strip_prefix(',') {
            Some(next) => rest = next,
            None if rest.starts_with(']') => {}
            None => return None,
        }
    }
}

/// A block list: every continuation line is `- scalar`, all at one indent.
fn block_list(lines: &[&str]) -> Option<Vec<String>> {
    let mut indent = None;
    let mut items = Vec::new();
    for line in lines {
        let body = line.trim_start();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        let depth = line.len() - body.len();
        if *indent.get_or_insert(depth) != depth {
            return None;
        }
        let item = if body == "-" { "" } else { body.strip_prefix("- ")? };
        let item = item.trim();
        let nested = item.starts_with("- ") || item == "-" || (!item.starts_with(['"', '\'']) && (item.contains(": ") || item.ends_with(':')));
        if nested || items.len() >= MAX_LIST {
            return None;
        }
        items.push(parse_scalar(item, true)?);
    }
    Some(items)
}

fn value_of(first: &str, rest: &[&str]) -> Value {
    let Some(colon) = first.find(':') else { return Value::Raw };
    let after = first.get(colon + 1..).unwrap_or("").trim();
    let comment_only = after.is_empty() || after.starts_with('#');
    let has_rest = rest.iter().any(|l| !l.trim().is_empty());
    if comment_only && has_rest {
        return block_list(rest).map_or(Value::Raw, Value::List);
    }
    if has_rest {
        return Value::Raw;
    }
    if after.starts_with('[') {
        return flow_list(after).map_or(Value::Raw, Value::List);
    }
    if comment_only {
        return Value::Scalar(String::new());
    }
    parse_scalar(after, true).map_or(Value::Raw, Value::Scalar)
}

/// The top-level keys of the front matter, in file order, with the values this reader
/// understands (scalars and lists of scalars); anything else is `Value::Raw`, never an error.
/// `Err` only when the block itself cannot be used: no closed block, over 64 KiB, or more than
/// [`MAX_KEYS`] keys.
pub fn read_entries(text: &str) -> Result<Vec<Entry>, FrontMatterError> {
    let p = parse(text)?;
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(line) = p.lines.get(i) {
        let Some(key) = key_of(line.text) else {
            i += 1;
            continue;
        };
        let range = entry_from(&p, i);
        let rest: Vec<&str> = p.lines.get(range.start + 1..range.end).unwrap_or(&[]).iter().map(|l| l.text).collect();
        if out.len() >= MAX_KEYS {
            return Err(FrontMatterError::TooLarge);
        }
        out.push(Entry { key: key.to_string(), value: value_of(line.text, &rest) });
        i = range.end.max(i + 1);
    }
    Ok(out)
}

/// Whether the text of a `trashed` value puts a page in the trash (file-format §4.1): `false`,
/// `null`, `~` and an empty value do not; any other value does.
pub fn is_trashed_value(value: &str) -> bool {
    let v = value.trim();
    !(v.is_empty() || v == "~" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("null"))
}

/// Reads the system keys. `Err(Missing)` when the file has no front matter. A `trashed` value that
/// is not a scalar (a list, a block scalar) reads as the text `(value)`: it is not an empty one.
pub fn read_meta(text: &str) -> Result<Meta, FrontMatterError> {
    let p = parse(text)?;
    let get = |key: &str| entry(&p, key).and_then(|r| p.lines.get(r.start)).and_then(|l| scalar_text(l.text));
    let trashed = entry(&p, "trashed").and_then(|r| {
        let first = p.lines.get(r.start)?;
        let more = p.lines.get(r.start + 1..r.end).unwrap_or(&[]).iter().any(|l| !l.text.trim().is_empty() && !l.text.trim_start().starts_with('#'));
        match scalar_text(first.text) {
            Some(v) if !more => Some(v),
            _ => Some("(value)".to_string()),
        }
    });
    Ok(Meta { id: get("id"), title: get("title"), order: get("order"), icon: get("icon"), created: get("created"), trashed })
}

/// Whether the file holds Git conflict markers: lines starting `<<<<<<<`, `=======` and
/// `>>>>>>>`, in that order, wherever they are (file-format §11).
pub fn has_conflict_markers(text: &str) -> bool {
    let mut markers = Markers::default();
    text.strip_prefix('\u{FEFF}').unwrap_or(text).lines().any(|line| markers.line(line.as_bytes()))
}

/// [`has_conflict_markers`] line by line, for a file too big to hold.
#[derive(Debug, Default)]
pub struct Markers {
    open: bool,
    split: bool,
}

impl Markers {
    /// The next line, of which the first seven bytes are enough; `true` once the file has shown
    /// all three markers.
    pub fn line(&mut self, line: &[u8]) -> bool {
        if line.starts_with(b"<<<<<<<") {
            self.open = true;
        } else if self.open && line.starts_with(b"=======") {
            self.split = true;
        } else if self.split && line.starts_with(b">>>>>>>") {
            return true;
        }
        false
    }
}

/// The two versions a text with conflict markers holds: this copy's and the incoming one, each
/// with the lines around the conflicts. The base part of a three-way conflict is in neither.
pub fn conflict_sides(text: &str) -> (String, String) {
    #[derive(Clone, Copy, PartialEq)]
    enum Part {
        Ours,
        Base,
        Theirs,
    }
    let (mut ours, mut theirs) = (String::new(), String::new());
    let mut open: Vec<Part> = Vec::new();
    // How many of the open conflicts are in a part that is not this side's.
    let (mut not_ours, mut not_theirs) = (0usize, 0usize);
    let (bom, rest) = text.strip_prefix('\u{FEFF}').map_or(("", text), |r| ("\u{FEFF}", r));
    ours.push_str(bom);
    theirs.push_str(bom);
    for line in rest.split_inclusive('\n') {
        let top = open.last().copied();
        if line.starts_with("<<<<<<<") {
            open.push(Part::Ours);
            not_theirs += 1;
        } else if top == Some(Part::Ours) && line.starts_with("|||||||") {
            if let Some(p) = open.last_mut() {
                *p = Part::Base;
            }
            not_ours += 1;
        } else if matches!(top, Some(Part::Ours | Part::Base)) && line.starts_with("=======") {
            if let Some(p) = open.last_mut() {
                *p = Part::Theirs;
            }
            // A base part is already not this copy's.
            if top == Some(Part::Ours) {
                not_ours += 1;
            }
            not_theirs -= 1;
        } else if top == Some(Part::Theirs) && line.starts_with(">>>>>>>") {
            open.pop();
            not_ours -= 1;
        } else {
            if not_ours == 0 {
                ours.push_str(line);
            }
            if not_theirs == 0 {
                theirs.push_str(line);
            }
        }
    }
    (ours, theirs)
}

/// The text of `value` as a YAML scalar: plain when that is safe, else double-quoted.
pub fn scalar(value: &str) -> String {
    if is_plain(value) {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FEFF}') => {
                let n = u32::from(c);
                if n <= 0xFF {
                    out.push_str(&format!("\\x{n:02X}"));
                } else {
                    out.push_str(&format!("\\u{n:04X}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_plain(v: &str) -> bool {
    let Some(first) = v.chars().next() else { return false };
    if v.trim() != v || v.ends_with(':') || v.contains(": ") || v.contains(" #") {
        return false;
    }
    if "-?:,[]{}#&*!|>'\"%@`".contains(first) {
        return false;
    }
    if v.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FEFF}')) {
        return false;
    }
    let lower = v.to_ascii_lowercase();
    if matches!(lower.as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n" | "null" | "~") {
        return false;
    }
    let numeric_start = first.is_ascii_digit() || (".+-".contains(first) && v.chars().nth(1).is_some_and(|c| c.is_ascii_digit()));
    !(numeric_start && !v.contains(char::is_whitespace))
}

/// Why a key could not be set.
pub type SetError = FrontMatterError;

/// Splits a leading front-matter block off `text`: the block's keys (the caller uses only the
/// ones it wants) and the text after the closing fence. Without a closed, readable block the
/// text is returned whole.
pub fn split_front_matter(text: &str) -> (Option<Meta>, &str) {
    let Ok(p) = parse(text) else { return (None, text) };
    let Some(tail) = text.get(p.close..) else { return (None, text) };
    let (line, eol) = split_line(tail);
    let Some(body) = tail.get(line.len() + eol.len()..) else { return (None, text) };
    (read_meta(text).ok(), body)
}

/// Sets (`Some(value)`: the text after `key: `, already a scalar) or removes (`None`) one system
/// key and returns the new file text. The key's own lines are replaced; a new key goes after the
/// last present key that comes before it in canonical order (or first); nothing else changes.
pub fn set_key(text: &str, key: &str, value: Option<&str>) -> Result<String, SetError> {
    let p = parse(text)?;
    let mut out = String::with_capacity(text.len() + 64);
    let line_at = |i: usize| p.starts.get(i).copied().unwrap_or(p.close);
    match (entry(&p, key), value) {
        (Some(r), Some(v)) => {
            let eol = p.lines.get(r.start).map_or(p.eol, |l| if l.eol.is_empty() { p.eol } else { l.eol });
            out.push_str(text.get(..line_at(r.start)).unwrap_or(""));
            out.push_str(&format!("{key}: {v}{eol}"));
            out.push_str(text.get(line_at(r.end)..).unwrap_or(""));
        }
        (Some(r), None) => {
            out.push_str(text.get(..line_at(r.start)).unwrap_or(""));
            out.push_str(text.get(line_at(r.end)..).unwrap_or(""));
        }
        (None, Some(v)) => {
            let rank = SYSTEM_KEYS.iter().position(|k| *k == key).unwrap_or(SYSTEM_KEYS.len());
            let after = SYSTEM_KEYS.iter().take(rank).rev().find_map(|k| entry(&p, k)).map_or(p.first, |r| line_at(r.end));
            out.push_str(text.get(..after).unwrap_or(""));
            out.push_str(&format!("{key}: {v}{}", p.eol));
            out.push_str(text.get(after..).unwrap_or(""));
        }
        (None, None) => return Ok(text.to_string()),
    }
    if out.len() > text.len() + MAX_BYTES {
        return Err(FrontMatterError::TooLarge);
    }
    parse(&out)?;
    // A key added to a block that holds the most keys would make it one that cannot be read.
    if value.is_some() {
        read_entries(&out)?;
    }
    Ok(out)
}

/// The text of a new page: the system keys that are `Some`, in canonical order, then the body.
/// `body` is written after one blank line, with LF line endings and exactly one final newline;
/// an empty body writes only the front matter.
pub fn new_page(meta: &Meta, body: &str) -> String {
    let mut out = String::from("---\n");
    let pairs = [
        ("id", &meta.id),
        ("title", &meta.title),
        ("order", &meta.order),
        ("icon", &meta.icon),
        ("created", &meta.created),
        ("trashed", &meta.trashed),
    ];
    for (key, value) in pairs {
        if let Some(v) = value {
            // Timestamps and ids are written as they are: they are plain by construction.
            let text = if matches!(key, "id" | "created" | "trashed") { v.clone() } else { scalar(v) };
            out.push_str(&format!("{key}: {text}\n"));
        }
    }
    out.push_str("---\n");
    let body = body.strip_prefix('\u{FEFF}').unwrap_or(body).replace("\r\n", "\n").replace('\r', "\n");
    let body = body.trim_matches('\n');
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\ntitle: Film brief\norder: a1\n# note\ntags: [a, b]\nnotes:\n  - one\n  - two\ncreated: 2026-11-25T10:14:03Z\n---\n\n## Body\n";

    #[test]
    fn reads_the_system_keys_and_ignores_the_rest() {
        let m = read_meta(FILE).unwrap_or_default();
        assert_eq!(m.id.as_deref(), Some("01JDX3Q5A0Z9V8K3F9X2AB"));
        assert_eq!(m.title.as_deref(), Some("Film brief"));
        assert_eq!(m.order.as_deref(), Some("a1"));
        assert_eq!(m.created.as_deref(), Some("2026-11-25T10:14:03Z"));
        assert_eq!((m.icon, m.trashed), (None, None));
    }

    #[test]
    fn reads_quoted_values_a_bom_and_crlf() {
        let t = "\u{FEFF}---\r\nid: \"01JDX3Q5A0Z9V8K3F9X2AB\"\r\ntitle: 'It''s'  # c\r\nicon: \"\\u00E9\\n\"\r\n---\r\nx";
        let m = read_meta(t).unwrap_or_default();
        assert_eq!(m.title.as_deref(), Some("It's"));
        assert_eq!(m.icon.as_deref(), Some("\u{e9}\n"));
        assert!(m.id.is_some());
    }

    #[test]
    fn a_file_without_front_matter_or_with_a_huge_one_is_refused() {
        assert_eq!(read_meta("# Title\n"), Err(FrontMatterError::Missing));
        assert_eq!(read_meta("---\nid: x\n"), Err(FrontMatterError::Missing), "no closing fence");
        assert_eq!(read_meta(""), Err(FrontMatterError::Missing));
        let big = format!("---\n{}---\n", "k: v\n".repeat(20_000));
        assert_eq!(read_meta(&big), Err(FrontMatterError::TooLarge));
    }

    #[test]
    fn setting_a_key_changes_only_its_own_lines() {
        let out = set_key(FILE, "title", Some("New")).unwrap_or_default();
        assert_eq!(out, FILE.replace("title: Film brief", "title: New"));
        let out = set_key(FILE, "trashed", Some("2026-12-01T00:00:00Z")).unwrap_or_default();
        assert_eq!(out, FILE.replace("created: 2026-11-25T10:14:03Z\n", "created: 2026-11-25T10:14:03Z\ntrashed: 2026-12-01T00:00:00Z\n"));
        assert_eq!(set_key(&out, "trashed", None).unwrap_or_default(), FILE, "remove undoes add");
        let out = set_key(FILE, "icon", Some("🎬")).unwrap_or_default();
        assert_eq!(out, FILE.replace("order: a1\n", "order: a1\nicon: 🎬\n"));
        assert_eq!(read_meta(&out).unwrap_or_default().icon.as_deref(), Some("🎬"));
        // A key with continuation lines is replaced and removed as a whole.
        assert_eq!(set_key(FILE, "notes", None).unwrap_or_default(), FILE.replace("notes:\n  - one\n  - two\n", ""));
    }

    #[test]
    fn a_new_key_in_an_empty_front_matter_goes_first_and_crlf_is_kept() {
        assert_eq!(set_key("---\n---\nbody", "id", Some("X")).unwrap_or_default(), "---\nid: X\n---\nbody");
        let out = set_key("---\r\nid: X\r\n---\r\nb\r\n", "title", Some("T")).unwrap_or_default();
        assert_eq!(out, "---\r\nid: X\r\ntitle: T\r\n---\r\nb\r\n");
        assert_eq!(set_key("no front matter", "title", Some("T")), Err(FrontMatterError::Missing));
    }

    #[test]
    fn scalars_round_trip_through_the_reader() {
        let cases = [
            "Film brief",
            "",
            " lead",
            "trail ",
            "a: b",
            "x #y",
            "ends:",
            "- dash",
            "true",
            "Null",
            "2026-01-01",
            "42",
            "3d",
            "2024 plan",
            "q\"uote\\",
            "two\nlines\ttab",
            "\u{7}bell",
            "\u{2028}",
            "🎬",
            "日本語",
            "'single'",
            "#hash",
            "%percent",
        ];
        for c in cases {
            let t = format!("---\ntitle: {}\n---\n", scalar(c));
            assert_eq!(read_meta(&t).ok().and_then(|m| m.title), Some(c.to_string()), "{c:?} -> {}", scalar(c));
        }
    }

    #[test]
    fn a_new_page_has_the_keys_in_canonical_order_and_a_clean_body() {
        let m = Meta {
            id: Some("01JDX3Q5A0Z9V8K3F9X2AB".into()),
            title: Some("T".into()),
            order: Some("V".into()),
            icon: Some("🎬".into()),
            created: Some("2026-11-25T10:14:03Z".into()),
            trashed: None,
        };
        let t = new_page(&m, "\r\n## H\r\n\r\ntext\r\n\r\n");
        assert_eq!(t, "---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\ntitle: T\norder: V\nicon: 🎬\ncreated: 2026-11-25T10:14:03Z\n---\n\n## H\n\ntext\n");
        assert_eq!(new_page(&m, ""), "---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\ntitle: T\norder: V\nicon: 🎬\ncreated: 2026-11-25T10:14:03Z\n---\n");
        assert_eq!(read_meta(&t).unwrap_or_default(), m);
    }

    #[test]
    fn a_blank_line_inside_a_multi_line_value_does_not_end_the_entry() {
        let t = "---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\ntitle: |\n  first\n\n  second\norder: V\n---\nbody\n";
        assert_eq!(set_key(t, "title", Some("New")).as_deref(), Ok("---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\ntitle: New\norder: V\n---\nbody\n"));
        assert_eq!(set_key(t, "title", None).as_deref(), Ok("---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\norder: V\n---\nbody\n"));
        // A blank line followed by a new key still ends the entry.
        let t = "---\ntitle: A\n\norder: V\n---\n";
        assert_eq!(set_key(t, "title", None).as_deref(), Ok("---\n\norder: V\n---\n"));
    }

    #[test]
    fn split_gives_title_and_icon_and_the_body_without_the_block() {
        let t = "---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\ntitle: T\nicon: \"x\"\nother: 1\n---\n\n## H\n";
        let (meta, body) = split_front_matter(t);
        let m = meta.unwrap_or_default();
        assert_eq!((m.title.as_deref(), m.icon.as_deref()), (Some("T"), Some("x")));
        assert_eq!(body, "\n## H\n");
        assert_eq!(split_front_matter("no block\n---\n"), (None, "no block\n---\n"));
        assert_eq!(split_front_matter("---\nnever closed\n"), (None, "---\nnever closed\n"));
    }

    #[test]
    fn conflict_markers_need_both_ends() {
        assert!(has_conflict_markers("a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> b\n"));
        assert!(!has_conflict_markers("Title\n=======\ntext\n"));
        assert!(!has_conflict_markers(">>>>>>> b\n<<<<<<< a\n"));
    }

    #[test]
    fn both_sides_of_a_conflict_with_a_base_part_are_whole() {
        let text = "a\n<<<<<<< a\nmine\n||||||| base\nold\n=======\nincoming\n>>>>>>> b\nafter\n";
        assert_eq!(conflict_sides(text), ("a\nmine\nafter\n".to_string(), "a\nincoming\nafter\n".to_string()));
    }
}
