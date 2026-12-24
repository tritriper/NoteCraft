//! Which addresses a link may open (SPEC §5.1.5), the one rule for the window and `text.setLink`.
//! The scheme is judged on the address as a browser reads it: case, spaces and control characters
//! before it, tabs and line breaks inside, character references and percent escapes. What is handed
//! to the system is the parsed address: a launcher reads what does not parse as a file's path.

use url::Url;

/// What following an address does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    /// `http`, `https`, `mailto`: opens on a click. The address to open.
    Open(String),
    /// Another scheme: the person is asked first and shown the whole address. The address to open.
    Ask(String),
    /// `javascript:`, `vbscript:`, `data:`, `file:` and a drive letter: kept as written, never opened.
    Never,
    /// It has a scheme and does not parse as an address: never handed to the system.
    Invalid,
    /// No scheme: not an address. A link inside the workspace, or nothing that opens.
    Local,
}

/// The schemes that never open; `text.setLink` refuses all of them but `file`.
const REFUSED: [&str; 4] = ["javascript", "vbscript", "data", "file"];
/// How many times an address is decoded again: far more than any reader does.
const ROUNDS: usize = 4;

/// What following `dest`, a link's destination, does.
pub fn address(dest: &str) -> Address {
    if refused_scheme(dest).is_some() {
        return Address::Never;
    }
    let read = cleaned(dest);
    let Some(judged) = scheme(&read) else { return Address::Local };
    if judged.len() == 1 {
        return Address::Never;
    }
    let web = judged.eq_ignore_ascii_case("http") || judged.eq_ignore_ascii_case("https");
    match Url::parse(&read) {
        Ok(url) if url.scheme().eq_ignore_ascii_case(judged) && (!web || url.host_str().is_some_and(|h| !h.is_empty())) => {
            if web || url.scheme() == "mailto" { Address::Open(url.into()) } else { Address::Ask(url.into()) }
        }
        _ => Address::Invalid,
    }
}

/// The scheme that never opens which `dest` has in any of the ways it can be read.
pub(crate) fn refused_scheme(dest: &str) -> Option<&'static str> {
    let mut read = cleaned(dest);
    for _ in 0..=ROUNDS {
        if let Some((head, _)) = read.split_once(':') {
            let head: String = head.chars().filter(|c| !c.is_control() && !c.is_whitespace()).collect();
            if let Some(found) = REFUSED.into_iter().find(|r| head.eq_ignore_ascii_case(r)) {
                return Some(found);
            }
        }
        let next = cleaned(&unescaped(&unreferenced(&read)));
        if next == read {
            break;
        }
        read = next;
    }
    None
}

/// Without the spaces and control characters around it, and without tabs and line breaks inside.
fn cleaned(dest: &str) -> String {
    dest.trim_matches(|c: char| c.is_control() || c.is_whitespace()).chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect()
}

/// The scheme of an address: a letter, then letters, digits, `+`, `-` or `.`, before `:`.
fn scheme(read: &str) -> Option<&str> {
    let (head, _) = read.split_once(':')?;
    let ok = head.starts_with(|c: char| c.is_ascii_alphabetic()) && head.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    ok.then_some(head)
}

/// With its percent escapes decoded; what is no escape stays.
fn unescaped(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |i: usize| bytes.get(i).and_then(|b| char::from(*b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match (b, hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(u8::try_from(high * 16 + low).unwrap_or(b'%'));
                i += 3;
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// With its numeric character references, and the named ones that can spell a scheme, decoded.
fn unreferenced(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(rest.get(..at).unwrap_or(""));
        rest = rest.get(at..).unwrap_or("");
        let (c, used) = reference(rest).unwrap_or(('&', 1));
        out.push(c);
        rest = rest.get(used..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// The reference `text` begins with, and how many bytes it takes.
fn reference(text: &str) -> Option<(char, usize)> {
    for (name, c) in [("&colon;", ':'), ("&Tab;", '\t'), ("&NewLine;", '\n'), ("&amp;", '&')] {
        if text.starts_with(name) {
            return Some((c, name.len()));
        }
    }
    let number = text.strip_prefix("&#")?;
    let (digits, radix) = match number.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16),
        None => (number, 10),
    };
    let length = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    let c = char::from_u32(u32::from_str_radix(digits.get(..length)?, radix).ok()?)?;
    let end = text.len() - digits.len() + length;
    Some((c, end + usize::from(digits.get(length..).is_some_and(|r| r.starts_with(';')))))
}
