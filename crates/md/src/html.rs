//! HTML of the clipboard to Markdown and back (US-L1-23, commands.md §3). What is read is a list of
//! blocks: headings, paragraphs, lists and to-dos, quotes, code, tables, dividers, with their marks
//! and links. Any other element gives its text; scripts, styles, comments and hidden text give
//! nothing, and an image gives a link to it: nothing is ever fetched.
//!
//! One walk over the tokens with a stack of open containers, at most [`DEPTH_MAX`] deep, and no
//! recursion: hostile HTML costs its size.

use craft_html::{Lexer, Options, Tag, Token, unescape};
use pulldown_cmark::{CowStr, Event, Parser, Tag as MdTag, TagEnd};

use crate::inline::{Link, Marks, Piece, write};
use crate::text::{TextKind, render_text};
use crate::{Code, options, write_code};

/// Containers deeper than this give their blocks to the one around them.
const DEPTH_MAX: usize = 24;
/// The most inline elements open at a time that are kept.
const INLINE_OPEN_MAX: usize = 64;
/// A longer paragraph, in bytes, loses its marks: writing them looks at the whole of it.
const MARKED_MAX: usize = 32 << 10;
/// The largest table that is made a table (SPEC §5.1.9).
const TABLE_MAX: (usize, usize) = (100, 20);

/// What the HTML that [`to_html`] writes carries, so that the app knows its own copy.
pub const HTML_MARK: &str = "data-notecraft";

const DROPPED: [&str; 12] = ["script", "style", "title", "template", "noscript", "svg", "math", "iframe", "object", "select", "audio", "video"];

fn is_void(name: &str) -> bool {
    matches!(name, "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta" | "source" | "track" | "wbr")
}

/// Whether the element ends the paragraph around it.
fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "body"
            | "caption"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "header"
            | "html"
            | "legend"
            | "main"
            | "menu"
            | "nav"
            | "p"
            | "search"
            | "section"
            | "summary"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Page,
    Quote,
    List { ordered: bool },
    Item { ordered: bool, todo: Option<bool> },
    Table,
    Cell,
}

/// A block already written, and whether a list follows it without a blank line.
struct Block {
    source: String,
    list: bool,
    text: bool,
}

struct Open {
    kind: Kind,
    blocks: Vec<Block>,
    /// The rows of a table.
    rows: Vec<Vec<String>>,
}

impl Open {
    fn new(kind: Kind) -> Open {
        Open { kind, blocks: Vec::new(), rows: Vec::new() }
    }
}

/// An inline element that is open: its name, the marks and the link it gives.
struct Inline {
    name: String,
    marks: Marks,
    link: Option<Link>,
}

struct Reader<'r> {
    refused: &'r dyn Fn(&str) -> bool,
    open: Vec<Open>,
    inline: Vec<Inline>,
    pieces: Vec<Piece>,
    heading: Option<u8>,
    /// The text and language of an open `pre`.
    pre: Option<(String, String)>,
    /// Containers past the depth that is kept: their end tags close nothing.
    ignored: Vec<String>,
}

/// `source` with `first` before its first line and `rest` before the others that are not blank.
fn prefixed(source: &str, first: &str, rest: &str, blank: &str) -> String {
    let mut out = String::with_capacity(source.len() + source.len() / 8);
    for (i, line) in source.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(if i == 0 {
            first
        } else if line.is_empty() {
            blank
        } else {
            rest
        });
        out.push_str(line);
    }
    out
}

fn joined(blocks: &[Block], tight_lists: bool) -> String {
    let mut out = String::new();
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            out.push_str(if tight_lists && b.list && i == 1 { "\n" } else { "\n\n" });
        }
        out.push_str(&b.source);
    }
    out
}

/// The text of `style` or an attribute says so.
fn says(tag: &Tag<'_>, property: &str, values: &[&str]) -> bool {
    tag.raw_attr("style").is_some_and(|style| {
        style.split(';').filter_map(|d| d.split_once(':')).any(|(name, value)| {
            name.trim().eq_ignore_ascii_case(property) && values.iter().any(|v| value.trim().to_ascii_lowercase().split_whitespace().any(|w| w == *v))
        })
    })
}

fn is_hidden(tag: &Tag<'_>) -> bool {
    tag.has("hidden") || says(tag, "display", &["none"]) || says(tag, "visibility", &["hidden"])
}

fn marks_of(tag: &Tag<'_>) -> Marks {
    let mut marks = match tag.name.as_str() {
        "b" | "strong" => Marks::BOLD,
        "i" | "em" | "cite" | "dfn" | "var" => Marks::ITALIC,
        "s" | "strike" | "del" => Marks::STRIKE,
        "code" | "kbd" | "samp" | "tt" => Marks::CODE,
        _ => Marks::NONE,
    };
    // Some programs wrap everything in a `<b>` that is not bold.
    if says(tag, "font-weight", &["normal", "400"]) {
        marks = marks.without(Marks::BOLD);
    }
    if says(tag, "font-weight", &["bold", "600", "700", "800", "900"]) {
        marks = marks.with(Marks::BOLD);
    }
    if says(tag, "font-style", &["italic"]) {
        marks = marks.with(Marks::ITALIC);
    }
    if says(tag, "text-decoration", &["line-through"]) || says(tag, "text-decoration-line", &["line-through"]) {
        marks = marks.with(Marks::STRIKE);
    }
    marks
}

impl Reader<'_> {
    fn top(&mut self) -> Option<&mut Open> {
        self.open.last_mut()
    }

    fn within(&self, wanted: impl Fn(Kind) -> bool) -> bool {
        self.open.iter().any(|o| wanted(o.kind))
    }

    fn marks(&self) -> Marks {
        self.inline.iter().fold(Marks::NONE, |m, i| m.with(i.marks))
    }

    /// Text between tags: white space runs are one space, none at the start of a paragraph.
    fn text(&mut self, raw: &str) {
        let text = unescape(raw);
        if let Some((code, _)) = self.pre.as_mut() {
            code.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
            return;
        }
        let (marks, link) = (self.marks(), self.inline.iter().rev().find_map(|i| i.link.clone()));
        let mut out = String::with_capacity(text.len());
        let ends_blank = |p: &[Piece]| p.last().is_none_or(|p| p.text.ends_with([' ', '\n']));
        let mut blank = ends_blank(&self.pieces);
        for c in text.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{C}') {
                if !blank {
                    out.push(' ');
                }
                blank = true;
            } else if !c.is_control() {
                out.push(c);
                blank = false;
            }
        }
        self.push(out, marks, link);
    }

    fn push(&mut self, text: String, marks: Marks, link: Option<Link>) {
        if text.is_empty() {
            return;
        }
        match self.pieces.last_mut() {
            Some(last) if last.marks == marks && last.link == link => last.text.push_str(&text),
            _ => self.pieces.push(Piece { text, marks, link }),
        }
    }

    /// Ends the paragraph that is open, if it says anything.
    fn flush(&mut self) {
        let mut pieces = std::mem::take(&mut self.pieces);
        while let Some(last) = pieces.last_mut() {
            last.text.truncate(last.text.trim_end_matches([' ', '\n']).len());
            if !last.text.is_empty() {
                break;
            }
            pieces.pop();
        }
        if pieces.is_empty() {
            return;
        }
        let one_line = self.heading.is_some() || self.within(|k| matches!(k, Kind::Item { .. } | Kind::Cell));
        if one_line {
            for p in &mut pieces {
                p.text = p.text.replace('\n', " ");
            }
        }
        let size: usize = pieces.iter().map(|p| p.text.len()).sum();
        let plain = || vec![Piece { text: pieces.iter().map(|p| p.text.as_str()).collect(), marks: Marks::NONE, link: None }];
        let marked = if size <= MARKED_MAX { write(&pieces) } else { Err(crate::Unrepresentable) };
        let text = marked.or_else(|_| if size <= MARKED_MAX { write(&plain()) } else { Err(crate::Unrepresentable) });
        let text = text.unwrap_or_else(|_| plain().iter().flat_map(|p| p.text.chars()).flat_map(escaped).collect());
        // A list item holds no heading.
        let kind = match self.heading.filter(|_| !self.within(|k| matches!(k, Kind::Item { .. } | Kind::Cell))) {
            Some(level) => TextKind::Heading(level.clamp(1, 3)),
            None => TextKind::Paragraph,
        };
        let in_cell = self.top().is_some_and(|o| o.kind == Kind::Cell);
        // A cell is one line, in which nothing starts a block.
        let source = if in_cell { Some(text) } else { render_text(kind, &text).ok().map(|r| r.0) };
        if let Some(source) = source {
            self.block(source, false, kind == TextKind::Paragraph);
        }
    }

    fn block(&mut self, source: String, list: bool, text: bool) {
        // A block straight in a list or a table is put in what holds it.
        if let Some(open) = self.open.iter_mut().rev().find(|o| !matches!(o.kind, Kind::List { .. } | Kind::Table)) {
            open.blocks.push(Block { source, list, text });
        }
    }

    fn enter(&mut self, name: &str, kind: Kind) {
        self.flush();
        if self.open.len() >= DEPTH_MAX || (kind == Kind::Table && self.within(|k| k == Kind::Cell)) {
            self.ignored.push(name.to_owned());
        } else {
            self.open.push(Open::new(kind));
        }
    }

    /// Closes the innermost container that `wanted` names, and those left open in it.
    fn leave(&mut self, name: &str, wanted: impl Fn(Kind) -> bool) {
        self.flush();
        if self.ignored.last().is_some_and(|n| n == name) {
            self.ignored.pop();
            return;
        }
        let Some(at) = self.open.iter().rposition(|o| wanted(o.kind)).filter(|at| *at > 0) else { return };
        while self.open.len() > at {
            self.close_top();
        }
    }

    fn close_top(&mut self) {
        let Some(open) = self.open.pop() else { return };
        match open.kind {
            Kind::Page => {}
            Kind::Quote if open.blocks.is_empty() => {}
            Kind::Quote => {
                let inner = joined(&open.blocks, false);
                self.block(prefixed(&inner, "> ", "> ", ">"), false, false);
            }
            Kind::Item { ordered, todo } => {
                let mut blocks = open.blocks;
                if !blocks.first().is_some_and(|b| b.text) {
                    if blocks.is_empty() && todo.is_none() {
                        return;
                    }
                    blocks.insert(0, Block { source: "&nbsp;".into(), list: false, text: true });
                }
                let marker = match (ordered, todo) {
                    (_, Some(true)) => "- [x] ",
                    (_, Some(false)) => "- [ ] ",
                    (true, None) => "1. ",
                    (false, None) => "- ",
                };
                let inside = if ordered && todo.is_none() { "   " } else { "  " };
                let source = prefixed(&joined(&blocks, true), marker, inside, "");
                // An item outside any list is a list of its own.
                match self.open.last_mut().filter(|o| matches!(o.kind, Kind::List { .. })) {
                    Some(list) => list.blocks.push(Block { source, list: true, text: false }),
                    None => self.block(source, true, false),
                }
            }
            Kind::List { .. } if open.blocks.is_empty() => {}
            Kind::List { .. } => {
                let source = open.blocks.iter().map(|b| b.source.as_str()).collect::<Vec<_>>().join("\n");
                self.block(source, true, false);
            }
            Kind::Cell => {
                let cell = open.blocks.iter().map(|b| b.source.replace('\n', " ")).collect::<Vec<_>>().join(" ");
                if let Some(row) = self.open.last_mut().and_then(|t| t.rows.last_mut()) {
                    row.push(cell);
                }
            }
            Kind::Table => self.table(open.rows),
        }
    }

    fn table(&mut self, mut rows: Vec<Vec<String>>) {
        rows.retain(|r| r.iter().any(|c| !c.is_empty()));
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return;
        }
        // One cell or one column is a layout, not a table; one too large is not made one either.
        if columns == 1 || rows.len() == 1 || columns > TABLE_MAX.1 || rows.len() > TABLE_MAX.0 {
            for row in rows {
                let line = row.iter().filter(|c| !c.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" ");
                if let Ok((source, _)) = render_text(TextKind::Paragraph, &line) {
                    self.block(source, false, true);
                }
            }
            return;
        }
        let mut lines = Vec::with_capacity(rows.len() + 1);
        for (r, row) in rows.iter().enumerate() {
            let cells: Vec<String> = (0..columns).map(|c| row.get(c).map_or_else(String::new, |t| t.replace('|', "\\|"))).collect();
            lines.push(format!("| {} |", cells.join(" | ")));
            if r == 0 {
                lines.push(format!("|{}", " --- |".repeat(columns)));
            }
        }
        self.block(lines.join("\n"), false, false);
    }

    fn start(&mut self, tag: &Tag<'_>) {
        let name = tag.name.as_str();
        if self.pre.is_some() {
            match name {
                "br" => self.text("\n"),
                "code" => {
                    let class = tag.attr("class").unwrap_or_default();
                    let language = class.split_whitespace().find_map(|c| c.strip_prefix("language-").or_else(|| c.strip_prefix("lang-")));
                    if let (Some((_, held)), Some(found)) = (self.pre.as_mut(), language) {
                        *held = found.chars().filter(|c| c.is_alphanumeric() || matches!(c, '+' | '-' | '#' | '.')).collect();
                    }
                }
                _ => {}
            }
            return;
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = name.get(1..).and_then(|n| n.parse().ok());
            }
            "ul" | "menu" | "dir" => self.enter(name, Kind::List { ordered: false }),
            "ol" => self.enter(name, Kind::List { ordered: true }),
            "li" => {
                // `</li>` is often left out.
                if matches!(self.open.last().map(|o| o.kind), Some(Kind::Item { .. })) {
                    self.leave(name, |k| matches!(k, Kind::Item { .. }));
                }
                let ordered = self.open.last().is_some_and(|o| o.kind == Kind::List { ordered: true });
                self.enter(name, Kind::Item { ordered, todo: None });
            }
            "blockquote" => self.enter(name, Kind::Quote),
            "table" => self.enter(name, Kind::Table),
            "tr" => {
                self.leave_cell();
                if let Some(table) = self.top().filter(|o| o.kind == Kind::Table) {
                    table.rows.push(Vec::new());
                }
            }
            "td" | "th" => {
                self.leave_cell();
                if self.top().is_some_and(|o| o.kind == Kind::Table) {
                    if self.top().is_some_and(|t| t.rows.is_empty())
                        && let Some(t) = self.top()
                    {
                        t.rows.push(Vec::new());
                    }
                    self.enter(name, Kind::Cell);
                }
            }
            "pre" => {
                self.flush();
                self.pre = Some((String::new(), String::new()));
            }
            "hr" => {
                self.flush();
                if !self.within(|k| k == Kind::Cell) {
                    self.block("---".to_owned(), false, false);
                }
            }
            "br" => {
                // Two in a row end the paragraph.
                if self.pieces.last().is_some_and(|p| p.text.ends_with('\n')) {
                    self.flush();
                } else if !self.pieces.is_empty() {
                    if let Some(last) = self.pieces.last_mut() {
                        last.text.truncate(last.text.trim_end_matches(' ').len());
                    }
                    let (marks, link) = (self.marks().without(Marks::CODE), self.pieces.last().and_then(|p| p.link.clone()));
                    self.push("\n".to_owned(), marks, link);
                }
            }
            "input" => {
                let is_box = tag.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox"));
                let checked = tag.has("checked");
                if let Some(Open { kind: Kind::Item { todo, .. }, blocks, .. }) = self.open.last_mut().filter(|_| is_box)
                    && blocks.is_empty()
                {
                    *todo = Some(checked);
                }
            }
            "img" => {
                let src = tag.attr("src").unwrap_or_default();
                let alt = tag.attr("alt").unwrap_or_default();
                let web = src.starts_with("https://") || src.starts_with("http://");
                let link = web.then(|| self.link(&src)).flatten();
                let said = if alt.trim().is_empty() { if link.is_some() { src.as_str() } else { "" } } else { alt.trim() };
                let text: String = said.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
                let marks = self.marks().without(Marks::CODE);
                self.push(text, marks, link);
            }
            _ if is_block(name) => self.flush(),
            _ if is_void(name) => {}
            _ => {
                let link = if name == "a" { tag.attr("href").and_then(|h| self.link(&h)) } else { None };
                if self.inline.len() < INLINE_OPEN_MAX {
                    self.inline.push(Inline { name: name.to_owned(), marks: marks_of(tag), link });
                }
            }
        }
    }

    /// A link to `address`, when it leads somewhere outside the page and its scheme is allowed.
    fn link(&self, address: &str) -> Option<Link> {
        let address = address.trim();
        let whole = ["https://", "http://", "mailto:"].iter().any(|s| address.get(..s.len()).is_some_and(|a| a.eq_ignore_ascii_case(s)));
        if !whole || (self.refused)(address) || address.chars().any(char::is_control) {
            return None;
        }
        // Written so that no character ends the destination.
        let mut dest = String::with_capacity(address.len());
        for c in address.chars() {
            match c {
                ' ' => dest.push_str("%20"),
                '(' => dest.push_str("%28"),
                ')' => dest.push_str("%29"),
                '<' => dest.push_str("%3C"),
                '>' => dest.push_str("%3E"),
                '\\' => dest.push_str("%5C"),
                c => dest.push(c),
            }
        }
        Some(Link { dest, title: String::new() })
    }

    fn leave_cell(&mut self) {
        let table = self.open.iter().rposition(|o| o.kind == Kind::Table);
        let cell = self.open.iter().rposition(|o| o.kind == Kind::Cell);
        if cell > table {
            self.leave("", |k| k == Kind::Cell);
        } else {
            self.flush();
        }
    }

    fn end(&mut self, name: &str) {
        if self.pre.is_some() {
            if name == "pre" {
                self.end_pre();
            }
            return;
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = None;
            }
            "ul" | "ol" | "menu" | "dir" => self.leave(name, |k| matches!(k, Kind::List { .. })),
            "li" => self.leave(name, |k| matches!(k, Kind::Item { .. })),
            "blockquote" => self.leave(name, |k| k == Kind::Quote),
            "table" => self.leave(name, |k| k == Kind::Table),
            "td" | "th" | "tr" => self.leave_cell(),
            _ if is_block(name) => self.flush(),
            _ => {
                if let Some(at) = self.inline.iter().rposition(|i| i.name == name) {
                    self.inline.remove(at);
                }
            }
        }
    }

    fn end_pre(&mut self) {
        let Some((text, language)) = self.pre.take() else { return };
        // The line break after `<pre>` is not part of it.
        let text = text.strip_prefix('\n').unwrap_or(&text).trim_end_matches('\n').to_owned();
        if text.trim().is_empty() {
            return;
        }
        if self.within(|k| k == Kind::Cell) {
            self.push(text.split_whitespace().collect::<Vec<_>>().join(" "), Marks::NONE, None);
            return;
        }
        let text: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
        if let Ok(source) = write_code(&Code { language, code: text }, None) {
            self.block(source.trim_end_matches('\n').to_owned(), false, false);
        }
    }
}

fn escaped(c: char) -> impl Iterator<Item = char> {
    c.is_ascii_punctuation().then_some('\\').into_iter().chain(std::iter::once(c))
}

/// The Markdown of the blocks that `html` shows. `refused` says which addresses no link may have.
pub fn from_html(html: &str, refused: &dyn Fn(&str) -> bool) -> String {
    let mut r =
        Reader { refused, open: vec![Open::new(Kind::Page)], inline: Vec::new(), pieces: Vec::new(), heading: None, pre: None, ignored: Vec::new() };
    // A hidden element: its name, and how many of that name are open in it.
    let mut hidden: Option<(String, usize)> = None;
    for token in Lexer::with(html, Options { drop: &DROPPED, ..Options::default() }) {
        if let Some((name, count)) = hidden.as_mut() {
            match &token {
                Token::Start(tag) if tag.name == *name => *count += 1,
                Token::End(end) if end == name => *count -= 1,
                _ => {}
            }
            if *count == 0 {
                hidden = None;
            }
            continue;
        }
        match token {
            Token::Text(text) => r.text(text),
            Token::Start(tag) if is_hidden(&tag) && !is_void(&tag.name) => hidden = Some((tag.name, 1)),
            Token::Start(tag) => r.start(&tag),
            Token::End(name) => r.end(&name),
        }
    }
    r.end_pre();
    r.flush();
    while r.open.len() > 1 {
        r.close_top();
    }
    r.open.pop().map(|page| joined(&page.blocks, false)).unwrap_or_default()
}

/// Whether a link means something away from the page it was written in.
fn leads_out(dest: &str) -> bool {
    ["https://", "http://", "mailto:"].iter().any(|s| dest.get(..s.len()).is_some_and(|d| d.eq_ignore_ascii_case(s)))
}

/// `markdown` as HTML for another program: what is written in HTML gives its text, an image its
/// alternative text, and a link inside the workspace its words.
pub fn to_html(markdown: &str) -> String {
    let mut skipped = Vec::new();
    let events = Parser::new_ext(markdown, options()).filter_map(|event| match event {
        Event::Html(html) | Event::InlineHtml(html) => {
            let text: String = Lexer::with(&html, Options { drop: &DROPPED, ..Options::default() })
                .filter_map(|t| if let Token::Text(t) = t { Some(unescape(t)) } else { None })
                .collect();
            (!text.trim().is_empty()).then(|| Event::Text(CowStr::from(text)))
        }
        Event::Start(MdTag::Image { .. }) | Event::End(TagEnd::Image) => None,
        Event::Start(MdTag::Link { ref dest_url, .. }) => {
            let out = leads_out(dest_url);
            skipped.push(!out);
            out.then_some(event)
        }
        Event::End(TagEnd::Link) => (!skipped.pop().unwrap_or(false)).then_some(event),
        event => Some(event),
    });
    let mut out = format!("<div {HTML_MARK}=\"1\">\n");
    pulldown_cmark::html::push_html(&mut out, events);
    out.push_str("</div>");
    out
}
