//! What reaches the streams: ASCII JSON, escaped and clipped text.

use std::io::{self, Write};

use serde_json::Value;

/// Longest piece of user-supplied text echoed in a message.
const CLIP: usize = 200;

/// Compact JSON with every non-ASCII character as `\uXXXX` (surrogate pairs above U+FFFF).
/// Non-ASCII characters occur only inside strings in compact JSON, so escaping them in the
/// serialised text leaves the value unchanged.
pub fn ascii_json(value: &Value) -> String {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
    let mut out = String::with_capacity(text.len());
    let mut units = [0u16; 2];
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

fn is_unsafe(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200E}' | '\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Text for a message: controls and bidi controls escaped, clipped to 200 characters.
pub fn safe_text(text: &str) -> String {
    let mut out = String::new();
    for (n, c) in text.chars().enumerate() {
        if n >= CLIP {
            out.push_str("...");
            break;
        }
        if is_unsafe(c) {
            out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

/// Same for an OS string (non-Unicode parts shown as the replacement character).
pub fn safe_os(text: &std::ffi::OsStr) -> String {
    safe_text(&text.to_string_lossy())
}

/// Writes the error object as the single stderr line. A failing stderr changes nothing.
pub fn write_error(stderr: &mut dyn Write, error: &Value) {
    let _ = writeln!(stderr, "{}", ascii_json(error));
    let _ = stderr.flush();
}

/// Writes `text` to stdout. `Ok(())` also for a closed pipe (the exit code stays); any other
/// failure is returned.
pub fn write_stdout(stdout: &mut dyn Write, text: &str) -> io::Result<()> {
    match stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_is_ascii_and_round_trips() {
        let v = json!({ "name": "Caf\u{e9} \u{65e5}\u{672c} \u{1F600} \u{202E}", "k\u{e9}": [1, null] });
        let text = ascii_json(&v);
        assert!(text.is_ascii());
        assert_eq!(serde_json::from_str::<Value>(&text).ok(), Some(v));
    }

    #[test]
    fn text_is_escaped_and_clipped() {
        let t = safe_text("a\u{1b}[2Jb\r\n\u{202E}c");
        assert!(!t.chars().any(is_unsafe));
        assert!(t.starts_with("a\\u{1b}"));
        assert!(safe_text(&"x".repeat(10_000)).chars().count() < 300);
    }
}
