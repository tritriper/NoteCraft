//! Path arithmetic for relative Markdown links (file-format §4.6): reading a destination, finding
//! the workspace path it names, and writing the relative path from another place.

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

/// Reads a destination as a relative link to a file: `None` for anything else (an absolute path,
/// a URL with a scheme, a fragment alone, a query, bad percent escapes). Whether the file is one a
/// move rewrites is [`is_workspace_file`]'s question, once the path is joined.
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
    if decoded.chars().any(char::is_control) {
        return None;
    }
    Some(Dest { encoded: decoded != path, path: decoded, fragment })
}

/// Whether the workspace path names a file a move keeps links to (file-format §4.6): a Markdown
/// item, or a file under `attachments/`.
pub(crate) fn is_workspace_file(path: &str) -> bool {
    path.ends_with(".md") || path.starts_with("attachments/")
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
    fn markdown_items_and_attachments_are_the_workspace_files() {
        assert_eq!(parse("../attachments/p.png#x").map(|d| d.path), Some("../attachments/p.png".to_string()));
        for yes in ["pages/a.md", "attachments/p.png", "attachments/sub/x"] {
            assert!(is_workspace_file(yes), "{yes}");
        }
        for no in ["pages/a/data.csv", "pages/p.png", "other/attachments/p.png", ""] {
            assert!(!is_workspace_file(no), "{no}");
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
