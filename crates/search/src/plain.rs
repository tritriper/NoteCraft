//! The text of a Markdown body as a reader sees it, one line per block: what is indexed and what
//! snippets show. Markup and link targets are dropped; the file names of attachments are kept.
//! One pass over each line: no input makes it re-scan the same text again and again.

use std::collections::HashMap;

use notecraft_md::{Document, Stretch, code_and_headings};

/// A block's text on one line.
pub(crate) struct Line {
    pub text: String,
    pub heading: bool,
}

pub(crate) fn lines(body: &str) -> Vec<Line> {
    // A body has no front matter: two rules at its head are rules.
    let doc = Document::parse_fragment(body);
    let stretches = code_and_headings(body);
    let mut next = 0;
    let mut out = Vec::new();
    for block in doc.blocks() {
        let Some(source) = body.get(block.span.clone()) else { continue };
        let mut text = String::new();
        // The heading being read, by its place in `stretches`.
        let mut heading: Option<(usize, String)> = None;
        let mut at = block.span.start;
        for line in source.split_inclusive('\n') {
            let (start, end) = (at, at + line.len());
            at = end;
            let line = line.trim_end_matches(['\r', '\n']);
            while stretches.get(next).is_some_and(|s| s.0.end <= start) {
                next += 1;
            }
            let here = stretches.get(next).filter(|s| s.0.start < end);
            if heading.as_ref().is_some_and(|h| here.is_none() || h.0 != next) {
                push(&mut out, heading.take().map_or_else(String::new, |h| h.1), true);
            }
            match here {
                Some((span, Stretch::Heading)) if span.start >= start || heading.is_some() => {
                    // What the block holds before the heading is a line of its own.
                    push(&mut out, std::mem::take(&mut text), false);
                    let held = heading.get_or_insert_with(|| (next, String::new()));
                    append(&mut held.1, &inline(unmarked(line)));
                }
                Some((span, Stretch::Code { quotes })) => {
                    let mut t = line.trim_start();
                    for _ in 0..*quotes {
                        t = t.strip_prefix('>').unwrap_or(t).trim_start();
                    }
                    // The fences are no text.
                    let edge = span.start >= start || span.end <= end;
                    if !(edge && (t.starts_with("```") || t.starts_with("~~~"))) {
                        append(&mut text, t);
                    }
                }
                _ => append(&mut text, &inline(unmarked(line))),
            }
        }
        push(&mut out, heading.map_or_else(String::new, |h| h.1), true);
        push(&mut out, text, false);
    }
    out
}

fn push(out: &mut Vec<Line>, text: String, heading: bool) {
    if !text.is_empty() {
        out.push(Line { text, heading });
    }
}

/// One line of Markdown as a reader sees it, without block markers, markup or link targets.
pub fn plain_line(line: &str) -> String {
    let mut out = String::new();
    append(&mut out, &inline(unmarked(line)));
    out
}

/// Adds `part` to `text` with single spaces.
fn append(text: &mut String, part: &str) {
    for word in part.split_whitespace() {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    }
}

/// The line without its block markers: quote, heading, list, task box, callout tag.
fn unmarked(line: &str) -> &str {
    let mut rest = line.trim_start();
    loop {
        let next = rest
            .strip_prefix('>')
            .or_else(|| rest.strip_prefix('#'))
            .or_else(|| rest.strip_prefix("- "))
            .or_else(|| rest.strip_prefix("* "))
            .or_else(|| rest.strip_prefix("+ "))
            .or_else(|| rest.strip_prefix("[ ] "))
            .or_else(|| rest.strip_prefix("[x] "))
            .or_else(|| rest.strip_prefix("[X] "))
            .or_else(|| rest.strip_prefix("[!").and_then(|t| t.split_once(']')).filter(|(tag, _)| tag.len() <= 12).map(|(_, after)| after))
            .or_else(|| {
                let digits = rest.bytes().take(9).take_while(u8::is_ascii_digit).count();
                (digits > 0).then(|| rest.get(digits..)).flatten().and_then(|t| t.strip_prefix(". ").or_else(|| t.strip_prefix(") ")))
            });
        match next {
            Some(n) => rest = n.trim_start(),
            None => return rest,
        }
    }
}

/// Finds `close` in what is left of a line, and stops looking once it is known to be absent.
struct Closer {
    close: &'static str,
    absent: bool,
}

impl Closer {
    fn find(&mut self, rest: &str) -> Option<usize> {
        if self.absent {
            return None;
        }
        let at = rest.find(self.close);
        self.absent = at.is_none();
        at
    }
}

fn entity(rest: &str) -> Option<(usize, char)> {
    [("&nbsp;", ' '), ("&#32;", ' '), ("&#9;", ' '), ("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>'), ("&quot;", '"')]
        .into_iter()
        .find_map(|(name, c)| rest.starts_with(name).then_some((name.len(), c)))
}

/// The runs of backticks of a line: their starts, by length, in order.
fn backtick_runs(line: &str) -> HashMap<usize, Vec<usize>> {
    let mut runs: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut start = None;
    for (at, b) in line.bytes().chain([0]).enumerate() {
        match (b == b'`', start) {
            (true, None) => start = Some(at),
            (false, Some(s)) => {
                runs.entry(at - s).or_default().push(s);
                start = None;
            }
            _ => {}
        }
    }
    runs
}

/// The line without inline markup; what inline code holds is kept as written.
fn inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut comment = Closer { close: "-->", absent: false };
    let mut tag = Closer { close: ">", absent: false };
    let mut target = Closer { close: ")", absent: false };
    let runs = backtick_runs(line);
    let mut at = 0;
    while let Some(rest) = line.get(at..) {
        let mut chars = rest.chars();
        let Some(c) = chars.next() else { break };
        let next = chars.next();
        let mut used = c.len_utf8();
        match c {
            '<' if rest.starts_with("<!--") => match comment.find(rest) {
                Some(end) => used = end + 3,
                None => out.push(c),
            },
            '<' if next.is_some_and(|n| n.is_ascii_alphabetic() || n == '/') => match tag.find(rest) {
                Some(end) => {
                    used = end + 1;
                    out.push(' ');
                }
                None => out.push(c),
            },
            '!' if next == Some('[') => {}
            '`' => {
                used = rest.bytes().take_while(|b| *b == b'`').count();
                // The next run of the same length closes the span; without one the run is dropped.
                let close = runs.get(&used).and_then(|starts| starts.get(starts.partition_point(|s| *s < at + used)));
                if let Some(&close) = close {
                    out.push_str(line.get(at + used..close).unwrap_or_default());
                    used = close + used - at;
                }
            }
            '[' | '*' | '~' => {}
            ']' if next == Some('(') => {
                if let Some(end) = target.find(rest) {
                    let destination = rest.get(2..end).unwrap_or("");
                    if destination.contains("attachments/") {
                        let path = destination.split([' ', '"']).next().unwrap_or("");
                        out.push(' ');
                        out.push_str(&path.rsplit('/').next().unwrap_or("").replace("%20", " "));
                    }
                    used = end + 1;
                }
            }
            ']' => {}
            '\\' if next.is_some_and(|n| n.is_ascii_punctuation()) => {
                if let Some(n) = next {
                    out.push(n);
                    used += n.len_utf8();
                }
            }
            '&' => match entity(rest) {
                Some((len, ch)) => {
                    out.push(ch);
                    used = len;
                }
                None => out.push(c),
            },
            '|' => out.push(' '),
            _ => out.push(c),
        }
        at += used;
    }
    out
}
