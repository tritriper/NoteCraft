//! A cheap test of whether a page's text can name any of a set of files (US-L1-02, ADR 0016 #10):
//! a move parses only the pages that pass it. It errs on the side of "yes": a page that passes may
//! not link into the set, a page that fails cannot (a link names its target's file name, or, for a
//! page, the short id at the end of it).

use std::collections::HashSet;

use crate::linkpath::decode;

/// The most names that need a substring search before every page counts as a candidate.
const COMPLEX_MAX: usize = 64;

/// Characters that end a path segment in the text of a link (or of a definition).
fn is_sep(c: char) -> bool {
    c.is_whitespace() || matches!(c, '/' | '(' | ')' | '<' | '>' | '"' | '\'' | '[' | ']' | '#' | '?' | '\\' | '`' | '|')
}

/// The file names (and short ids) of a set of files, lower case.
pub(crate) struct Mentions {
    /// Names without characters that end a segment: found by looking at each segment.
    names: HashSet<String>,
    /// The short ids of the pages among them.
    tokens: HashSet<String>,
    /// Names with such characters: found by a substring search.
    complex: Vec<String>,
    everything: bool,
}

impl Mentions {
    pub fn new() -> Mentions {
        Mentions { names: HashSet::new(), tokens: HashSet::new(), complex: Vec::new(), everything: false }
    }

    /// Adds the file at `path`. A Markdown file counts by its name without `.md`, another file by
    /// its whole name; `token` is the short id at the end of a page's name, when it has one.
    pub fn add(&mut self, path: &str, token: Option<String>) {
        let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
        let name = name.strip_suffix(".md").map_or(name.clone(), str::to_string);
        if name.is_empty() {
            self.everything = true;
            return;
        }
        if name.contains(is_sep) {
            // Written as it is, or with those characters escaped.
            let mut escaped = String::new();
            for c in name.chars() {
                if is_sep(c) {
                    let mut buf = [0u8; 4];
                    for b in c.encode_utf8(&mut buf).bytes() {
                        escaped.push_str(&format!("%{b:02x}"));
                    }
                } else {
                    escaped.push(c);
                }
            }
            self.complex.push(name);
            self.complex.push(escaped);
            self.everything |= self.complex.len() > COMPLEX_MAX;
        } else {
            self.names.insert(name);
        }
        if let Some(t) = token {
            self.tokens.insert(t.to_lowercase());
        }
    }

    /// Whether `text` may name one of the files.
    pub fn in_text(&self, text: &str) -> bool {
        if self.everything {
            return true;
        }
        let lower = text.to_lowercase();
        if self.complex.iter().any(|c| lower.contains(c.as_str())) {
            return true;
        }
        lower.split(is_sep).filter(|s| !s.is_empty()).any(|segment| {
            let decoded = if segment.contains('%') { decode(segment) } else { None };
            let segment = decoded.as_deref().unwrap_or(segment);
            let stem = segment.strip_suffix(".md").unwrap_or(segment);
            self.names.contains(stem) || self.names.contains(segment) || self.tokens.contains(stem.rsplit('-').next().unwrap_or(stem))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_passes_when_it_names_a_file_its_stem_its_short_id_or_an_encoded_name() {
        let mut m = Mentions::new();
        m.add("pages/a/note-abcdefg1.md", Some("abcdefg1".into()));
        m.add("pages/a/my page.md", None);
        m.add("pages/a/data.csv", None);
        assert!(m.in_text("see [x](../a/note-abcdefg1.md#h)"));
        assert!(m.in_text("a stale slug: [x](old-slug-ABCDEFG1.md)"));
        assert!(m.in_text("[x](<my page.md>)") && m.in_text("[x](my%20page.md)"));
        assert!(m.in_text("![x](a/data.csv)"));
        assert!(!m.in_text("[x](other.md) and note, abcdefg and data.txt"));
    }
}
