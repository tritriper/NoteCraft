//! File names of pages (file-format §2.1): short ids with their collision extension, and slugs.

use crate::id::Id;

/// The shortest short id, in characters.
pub const SHORT_MIN: usize = 8;
/// The most characters of a slug.
pub const SLUG_MAX: usize = 60;

impl Id {
    /// The last `len` characters of the text form, lower case. `len` is clamped to 1..=26.
    pub fn short(self, len: usize) -> String {
        let text = self.to_string();
        let len = len.clamp(1, Id::LEN);
        text.get(Id::LEN - len..).unwrap_or(&text).to_ascii_lowercase()
    }
}

/// The short id of `id` for a file name: the last 8 characters, or 10, 12, … while `taken` says
/// another item already uses that text; the whole id when every length is taken.
pub fn short_id(id: Id, taken: &dyn Fn(&str) -> bool) -> String {
    let mut len = SHORT_MIN;
    while len < Id::LEN {
        let candidate = id.short(len);
        if !taken(&candidate) {
            return candidate;
        }
        len += 2;
    }
    id.short(Id::LEN)
}

/// Letters that NFKD would split into a base letter and a mark, and the compatibility forms of
/// Latin text, with the ASCII they fold to. Other scripts are not letters here (they become `-`).
const FOLD: &[(&str, &str)] = &[
    ("àáâãäåāăąǎȁȃạảấầẩẫậắằẳẵặ", "a"),
    ("æǣǽ", "ae"),
    ("çćĉċčƈ", "c"),
    ("ďđƌ", "d"),
    ("èéêëēĕėęěȅȇẹẻẽếềểễệ", "e"),
    ("ƒ", "f"),
    ("ĝğġģǧ", "g"),
    ("ĥħ", "h"),
    ("ìíîïĩīĭįıǐȉȋỉị", "i"),
    ("ĵ", "j"),
    ("ķƙ", "k"),
    ("ĺļľŀł", "l"),
    ("ñńņňŉ", "n"),
    ("òóôõöøōŏőơǒǫȍȏọỏốồổỗộớờởỡợ", "o"),
    ("œ", "oe"),
    ("ŕŗřȑȓ", "r"),
    ("śŝşšș", "s"),
    ("ß", "ss"),
    ("ţťŧț", "t"),
    ("ùúûüũūŭůűųưǔȕȗụủứừửữự", "u"),
    ("ŵ", "w"),
    ("ýÿŷỳỹỷ", "y"),
    ("źżž", "z"),
    ("þ", "th"),
    ("ð", "d"),
    ("ﬀ", "ff"),
    ("ﬁ", "fi"),
    ("ﬂ", "fl"),
    ("¹", "1"),
    ("²", "2"),
    ("³", "3"),
];

/// Appends the ASCII form of `c` (already lower case) to `out`: letters and digits as they are,
/// full-width forms and Latin letters with marks folded, everything else as a separator.
/// Returns whether `c` produced anything.
fn fold_into(c: char, out: &mut String) -> bool {
    if c.is_ascii_alphanumeric() {
        out.push(c);
        return true;
    }
    // Full-width ASCII (U+FF01..U+FF5E) is the compatibility form of U+0021..U+007E.
    if let Some(ascii) = u32::from(c).checked_sub(0xFEE0).filter(|_| ('\u{FF01}'..='\u{FF5E}').contains(&c)).and_then(char::from_u32) {
        let lower = ascii.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            return true;
        }
        return false;
    }
    match FOLD.iter().find(|(set, _)| set.contains(c)) {
        Some((_, ascii)) => {
            out.push_str(ascii);
            true
        }
        None => false,
    }
}

/// The slug of a title: lower case, ASCII-folded, runs of anything else become one `-`, trimmed,
/// at most 60 characters; `untitled` when nothing is left. Combining marks are dropped, so a
/// title typed with decomposed letters gives the same slug.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in title.chars().flat_map(char::to_lowercase) {
        if ('\u{300}'..='\u{36F}').contains(&c) {
            continue;
        }
        let mut piece = String::new();
        if fold_into(c, &mut piece) {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push_str(&piece);
        } else {
            pending_dash = true;
        }
        if out.len() >= SLUG_MAX {
            break;
        }
    }
    out.truncate(SLUG_MAX);
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "untitled".to_string() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_fold_collapse_trim_and_cap() {
        assert_eq!(slug("Film brief"), "film-brief");
        assert_eq!(slug("  --Café Münster – Été!! "), "cafe-munster-ete");
        assert_eq!(slug("Cafe\u{301}"), "cafe", "a decomposed accent is dropped");
        assert_eq!(slug("ＡＢＣ １２３"), "abc-123");
        assert_eq!(slug("Straße ﬁn"), "strasse-fin");
        assert_eq!(slug("日本語 / ../.."), "untitled");
        assert_eq!(slug(""), "untitled");
        let long = slug(&"ab ".repeat(100));
        assert!(long.len() <= SLUG_MAX && !long.ends_with('-'));
        assert!(slug(&"é".repeat(1000)).len() <= SLUG_MAX);
    }

    #[test]
    fn a_slug_is_always_a_safe_file_name_part() {
        for t in ["a/b\\c:d", "CON", "x.", "..", "a\0b", "\u{202e}rtl"] {
            let s = slug(t);
            assert!(s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'), "{t:?} -> {s}");
        }
    }

    #[test]
    fn short_ids_are_the_last_characters_in_lower_case_and_grow_on_collision() {
        let id = Id::parse("01JDX3Q5A0Z9V8K3F9X2AB").unwrap_or_else(|_| Id::from_bytes([1; 16]));
        let text = id.to_string();
        assert_eq!(id.short(8), text[18..].to_ascii_lowercase());
        assert_eq!(short_id(id, &|_| false), id.short(8));
        let eight = id.short(8);
        assert_eq!(short_id(id, &|s| s == eight), id.short(10));
        let (eight, ten) = (id.short(8), id.short(10));
        assert_eq!(short_id(id, &|s| s == eight || s == ten), id.short(12));
        assert_eq!(short_id(id, &|_| true), id.short(26), "the whole id is the last resort");
        assert_eq!(id.short(0).len(), 1);
        assert_eq!(id.short(99).len(), 26);
    }
}
