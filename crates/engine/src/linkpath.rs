//! Path arithmetic for relative Markdown links (file-format §4.6): reading a destination, finding
//! the workspace path it names, and writing the relative path from another place.

use std::collections::HashMap;

use notecraft_model::Id;

use crate::pages::strip_md;

/// A link destination split into its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dest<'a> {
    /// The path part, percent-decoded.
    pub path: String,
    /// Whether the path part had percent escapes: the new one is written the same way.
    pub encoded: bool,
    /// The fragment with its `#`, as written, or empty.
    pub fragment: &'a str,
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let hi = hex(*bytes.get(i + 1)?)?;
            let lo = hex(*bytes.get(i + 2)?)?;
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Reads a destination as a relative link to a file of the workspace, of any kind (file-format
/// §4.6): `None` for anything else (an absolute path, a URL with a scheme, a fragment alone, a
/// query, bad percent escapes, a path that names a folder by its form).
pub(crate) fn parse(raw: &str) -> Option<Dest<'_>> {
    let (path, fragment) = match raw.find('#') {
        Some(at) => (raw.get(..at)?, raw.get(at..)?),
        None => (raw, ""),
    };
    let first = path.split('/').next().unwrap_or("");
    if path.is_empty() || path.starts_with('/') || path.starts_with('\\') || first.contains(':') || path.contains('?') || path.contains('\\') {
        return None;
    }
    let decoded = decode(path)?;
    let last = decoded.rsplit('/').next().unwrap_or("");
    if decoded.chars().any(char::is_control) || matches!(last, "" | "." | "..") {
        return None;
    }
    Some(Dest { encoded: decoded != path, path: decoded, fragment })
}

/// The path part of any relative destination (a file of any kind, a query and a fragment cut off,
/// percent escapes decoded): `None` for an absolute path, a URL with a scheme or an empty path.
pub(crate) fn plain_path(raw: &str) -> Option<String> {
    let path = raw.split(['#', '?']).next().unwrap_or("");
    let first = path.split('/').next().unwrap_or("");
    if path.is_empty() || path.starts_with('/') || path.starts_with('\\') || first.contains(':') || path.contains('\\') {
        return None;
    }
    let decoded = decode(path)?;
    (!decoded.chars().any(char::is_control)).then_some(decoded)
}

/// The workspace path that `rel` names when written in a file inside `dir`; `None` when it leaves
/// the workspace.
pub(crate) fn join(dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// The relative path to the file `to` from a file inside `from_dir`.
pub(crate) fn relative(from_dir: &str, to: &str) -> String {
    let from: Vec<&str> = from_dir.split('/').filter(|p| !p.is_empty()).collect();
    let target: Vec<&str> = to.split('/').filter(|p| !p.is_empty()).collect();
    // The file name is never part of the common folder.
    let folders = target.len().saturating_sub(1);
    let common = from.iter().zip(&target).take(folders).take_while(|(a, b)| a == b).count();
    let mut out: Vec<&str> = std::iter::repeat_n("..", from.len().saturating_sub(common)).collect();
    out.extend(target.iter().skip(common));
    out.join("/")
}

/// The folder part of a workspace path.
pub(crate) fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(f, _)| f)
}

/// A path written as a link destination. Characters that would change what the link means are
/// always escaped; with `all`, the ones that need brackets or a title are too.
pub(crate) fn write(path: &str, all: bool) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        let escape = c == '%'
            || c == '#'
            || c == '?'
            || c == '<'
            || c == '>'
            || c == '\\'
            || c.is_control()
            || (all && matches!(c, ' ' | '(' | ')' | '"' | '\''));
        if escape {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// What a link's path names (file-format §4.6): the file whose short id ends the file name, else
/// the one at that exact path.
pub(crate) enum Named<T> {
    Item(T),
    /// No item has that name.
    Unknown,
    /// More than one item claims the short id and none is at the path.
    Ambiguous,
}

/// The items a link can name, by path and by the short id at the end of their file names.
pub(crate) struct Resolver<'a, T> {
    by_path: HashMap<&'a str, (T, bool)>,
    by_token: HashMap<String, Vec<(&'a str, T)>>,
}

impl<'a, T: Copy> Resolver<'a, T> {
    pub fn new() -> Resolver<'a, T> {
        Resolver { by_path: HashMap::new(), by_token: HashMap::new() }
    }

    /// `adopted`: the file has no id of its own, so its name has no short id (file-format §2.1):
    /// it resolves by path.
    pub fn add(&mut self, path: &'a str, id: Id, adopted: bool, item: T) {
        self.by_path.insert(path, (item, adopted));
        if adopted {
            return;
        }
        let token = token_of(path);
        if token.len() >= 8 && id.to_string().to_ascii_lowercase().ends_with(&token) {
            self.by_token.entry(token).or_default().push((path, item));
        }
    }

    /// The item at exactly `path` and whether it is adopted.
    pub fn at(&self, path: &str) -> Option<(T, bool)> {
        self.by_path.get(path).copied()
    }

    pub fn find(&self, path: &str) -> Named<T> {
        if strip_md(path).is_none() {
            return Named::Unknown;
        }
        if let Some(candidates) = self.by_token.get(&token_of(path)) {
            return match candidates.as_slice() {
                [(_, one)] => Named::Item(*one),
                many => many.iter().find(|(p, _)| *p == path).map_or(Named::Ambiguous, |(_, item)| Named::Item(*item)),
            };
        }
        self.by_path.get(path).map_or(Named::Unknown, |(item, _)| Named::Item(*item))
    }
}

/// The last dash-separated part of a file name without `.md`, lower case.
pub(crate) fn token_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = strip_md(name).unwrap_or(name);
    stem.rsplit('-').next().unwrap_or(stem).to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_relative_markdown_links_are_read() {
        let d = parse("a/b%20c.md#top").unwrap();
        assert_eq!((d.path.as_str(), d.encoded, d.fragment), ("a/b c.md", true, "#top"));
        assert_eq!(parse("../x.md").map(|d| d.path), Some("../x.md".to_string()));
        for no in ["", "#top", "/abs.md", "https://x.org/a.md", "mailto:a@b.md", "a.md?x=1", "a%2.md", "a%ZZ.md", "a\\b.md", "%FF.md", "a%00.md"] {
            assert!(parse(no).is_none(), "{no}");
        }
    }

    #[test]
    fn a_file_of_any_kind_is_read_and_a_folder_by_its_form_is_not() {
        assert_eq!(parse("../attachments/p.png#x").map(|d| d.path), Some("../attachments/p.png".to_string()));
        for yes in ["a/data.csv", "p.png", "a/b.md#x", "./a/.hidden"] {
            assert!(parse(yes).is_some(), "{yes}");
        }
        for no in ["a/", "..", "../", ".", "a/b/.."] {
            assert!(parse(no).is_none(), "{no}");
        }
    }

    #[test]
    fn join_and_relative_are_inverse_and_never_leave_the_workspace() {
        assert_eq!(join("pages/a", "../b/c.md").as_deref(), Some("pages/b/c.md"));
        assert_eq!(join("pages", "./c.md").as_deref(), Some("pages/c.md"));
        assert_eq!(join("pages", "../../c.md"), None);
        for (from, to) in [
            ("pages/a", "pages/b/c.md"),
            ("pages", "pages/c.md"),
            ("pages/a/b", "pages/a/c.md"),
            ("pages/a", "pages/a/x/y.md"),
            ("pages/a", "attachments/f.md"),
        ] {
            assert_eq!(join(from, &relative(from, to)).as_deref(), Some(to), "{from} -> {to}");
        }
        assert_eq!(relative("pages/x", "pages/x/y.md"), "y.md");
        assert_eq!(relative("pages/x/y", "pages/x.md"), "../../x.md");
    }

    #[test]
    fn written_paths_escape_what_would_change_the_meaning() {
        assert_eq!(write("my notes #1.md", false), "my notes %231.md");
        assert_eq!(write("my notes.md", true), "my%20notes.md");
        assert_eq!(parse(&write("a%b ?c<d>.md", true)).map(|d| d.path), Some("a%b ?c<d>.md".to_string()));
    }
}
