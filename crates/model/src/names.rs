//! File names of pages (file-format §2.1): short ids with their collision extension, and slugs.

use unicode_normalization::UnicodeNormalization;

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

impl Id {
    /// Whether `short` (a short id given as a parameter, any case) is the end of this id's text.
    /// Text that [`is_short_id_text`] refuses never matches.
    pub fn ends_with_short(self, short: &str) -> bool {
        is_short_id_text(short) && self.short(short.len()) == short.to_ascii_lowercase()
    }
}

/// Whether `text` can be a short id given as a parameter (commands.md §1): 8 to 26 characters of
/// the id alphabet, in any case. A whole id (26 characters) is a short id too; whether it is a valid
/// id is [`Id::parse`]'s question.
pub fn is_short_id_text(text: &str) -> bool {
    (SHORT_MIN..=Id::LEN).contains(&text.len()) && text.bytes().all(|b| crate::id::decode(b).is_some())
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

/// Latin letters that NFKD does not split into a base letter and a mark, with the ASCII they fold to.
const FOLD: &[(char, &str)] =
    &[('ß', "ss"), ('æ', "ae"), ('œ', "oe"), ('ø', "o"), ('đ', "d"), ('ð', "d"), ('ł', "l"), ('þ', "th"), ('ħ', "h"), ('ı', "i"), ('ŧ', "t")];

/// The slug of a title (file-format §2.1): Unicode NFKD, combining marks dropped, ASCII letters
/// and numerals lower-cased, the few Latin letters NFKD leaves whole folded by a small table,
/// every other run of characters one `-`, trimmed, at most 60 characters; `untitled` when
/// nothing is left (a title in a script with no ASCII form, such as Greek or CJK, gives
/// `untitled`; the file name then is `untitled-<shortid>.md`, unique through its short id).
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in title.nfkd().flat_map(char::to_lowercase) {
        if ('\u{300}'..='\u{36F}').contains(&c) {
            continue;
        }
        let folded =
            if c.is_ascii_alphanumeric() { Some(c.to_string()) } else { FOLD.iter().find(|(from, _)| *from == c).map(|(_, to)| (*to).to_string()) };
        match folded {
            Some(piece) => {
                if pending_dash && !out.is_empty() {
                    out.push('-');
                }
                pending_dash = false;
                out.push_str(&piece);
            }
            None => pending_dash = true,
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
        assert_eq!(slug("Straße ﬁn ²"), "strasse-fin-2");
        assert_eq!(slug("Ångström Łódź Øl"), "angstrom-lodz-ol");
        assert_eq!(slug("Ａ\u{FF0D}ｚ"), "a-z");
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
