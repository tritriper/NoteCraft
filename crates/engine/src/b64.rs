//! Reading standard base64 (RFC 4648), the form `attachment.add` takes data in.

fn value(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => u32::from(c - b'A'),
        b'a'..=b'z' => u32::from(c - b'a') + 26,
        b'0'..=b'9' => u32::from(c - b'0') + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

/// How many bytes `text` stands for, line breaks left out of the count at most.
pub(crate) fn decoded_len(text: &str) -> usize {
    text.trim_end_matches(['=', '\r', '\n']).len() / 4 * 3 + 2
}

/// The bytes `text` stands for: with or without its padding, line breaks ignored. `None` when it is
/// not base64.
pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(decoded_len(text));
    let (mut bits, mut held, mut padding) = (0u32, 0u32, 0usize);
    let mut count = 0usize;
    for c in text.bytes().filter(|c| !matches!(c, b'\r' | b'\n')) {
        if c == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return None;
        }
        bits = (bits << 6) | value(c)?;
        held += 6;
        count += 1;
        if held >= 8 {
            held -= 8;
            out.push(((bits >> held) & 0xFF) as u8);
            bits &= (1 << held) - 1;
        }
    }
    let whole = matches!((count % 4, padding), (0, 0) | (2, 0 | 2) | (3, 0 | 1));
    (whole && bits == 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn the_vectors_of_the_rfc_are_read_and_anything_else_is_refused() {
        for (text, bytes) in [("", ""), ("Zg==", "f"), ("Zm8=", "fo"), ("Zm9v", "foo"), ("Zm9vYg", "foob"), ("Zm9v\r\nYmFy", "foobar")] {
            assert_eq!(decode(text).as_deref(), Some(bytes.as_bytes()), "{text}");
        }
        for text in ["Z", "Zg=", "Zg==Zg==", "Zh==", "Zm9v!", "Zm-_", "Zm9vZ", "é", "Zg==="] {
            assert_eq!(decode(text), None, "{text}");
        }
    }
}
