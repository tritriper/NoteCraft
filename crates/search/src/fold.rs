//! Case and accent folding, and the word segmentation that goes with it.

use std::ops::Range;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// The most characters a folded word keeps; longer words are cut.
const WORD_MAX: usize = 128;
/// The most characters of the snippet text that highlighting measures inside one word.
const MEASURE_MAX: usize = 256;

/// Whether an accent on `base` is only an accent. Elsewhere a mark is part of the letter (Japanese
/// voicing marks, Indic vowels, the Cyrillic short i) and stays.
fn latin_or_greek(base: char) -> bool {
    matches!(base, 'a'..='z' | 'A'..='Z' | '\u{C0}'..='\u{2AF}' | '\u{370}'..='\u{3FF}' | '\u{1E00}'..='\u{1FFF}' | '\u{2C60}'..='\u{2C7F}' | '\u{A720}'..='\u{A7FF}')
}

/// The combining diacritical mark blocks.
fn diacritic(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// Whether `mark` on the Cyrillic letter `base` is only an accent: the stress marks of a vowel, and
/// the dots of the io. The short i, the yi, the gje and the kje are letters of their own.
fn cyrillic_accent(base: char, mark: char) -> bool {
    match mark {
        '\u{300}' | '\u{301}' => matches!(base, 'а' | 'е' | 'и' | 'о' | 'у' | 'ы' | 'э' | 'ю' | 'я' | 'і' | 'ѵ'),
        '\u{308}' => base == 'е',
        _ => false,
    }
}

/// Letters that no decomposition splits into a plain letter and a mark.
fn whole_letter(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'ø' => "o",
        'đ' | 'ð' => "d",
        'ł' => "l",
        'þ' => "th",
        'ħ' => "h",
        'ı' => "i",
        'ŧ' => "t",
        'ς' => "σ",
        _ => return None,
    })
}

/// `text` without case and accents (NFD, lower case, marks dropped, NFC). Folding twice gives the
/// same text, and letters of other scripts are kept.
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    // Decomposed twice: lower-casing can produce a composed letter.
    let lowered: String = text.nfd().flat_map(char::to_lowercase).collect();
    let mut out = String::with_capacity(lowered.len());
    let mut base = ' ';
    for c in lowered.nfd() {
        if is_combining_mark(c) {
            if (diacritic(c) && latin_or_greek(base)) || cyrillic_accent(base, c) {
                continue;
            }
            out.push(c);
            continue;
        }
        base = c;
        match whole_letter(c) {
            Some(s) => out.push_str(s),
            None => out.push(c),
        }
    }
    out.nfc().collect()
}

/// A character of a script written without spaces that is searched one character at a time.
fn stands_alone(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF66}'..='\u{FF9F}' | '\u{20000}'..='\u{3FFFF}')
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || is_combining_mark(c)
}

/// One word: where it is in the text (bytes) and its folded form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Word {
    pub span: Range<usize>,
    pub folded: String,
}

fn push_word(out: &mut Vec<Word>, text: &str, span: Range<usize>) {
    let Some(raw) = text.get(span.clone()) else { return };
    let mut folded = fold(raw);
    if let Some((at, _)) = folded.char_indices().nth(WORD_MAX) {
        folded.truncate(at);
    }
    if !folded.is_empty() {
        out.push(Word { span, folded });
    }
}

/// The words of `text`: runs of letters, digits and their marks; a Han or kana character is a word
/// of its own.
pub(crate) fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut alone = false;
    for (at, c) in text.char_indices() {
        let part = in_word(c);
        let single = stands_alone(c);
        // A mark stays with the character before it; anything else ends a lone character.
        let breaks = !part || single || (alone && !is_combining_mark(c));
        if breaks && let Some(s) = start.take() {
            push_word(&mut out, text, s..at);
        }
        if part && start.is_none() {
            start = Some(at);
            alone = single;
        }
    }
    if let Some(s) = start {
        push_word(&mut out, text, s..text.len());
    }
    out
}

/// How many bytes of `word` (original text) fold to the first `folded_chars` characters.
pub(crate) fn prefix_len(word: &str, folded_chars: usize) -> usize {
    for (at, c) in word.char_indices().take(MEASURE_MAX) {
        let end = at + c.len_utf8();
        if word.get(..end).is_some_and(|head| fold(head).chars().count() >= folded_chars) {
            // Marks that follow belong to the last letter.
            let tail: usize = word.get(end..).map_or(0, |t| t.chars().take_while(|c| is_combining_mark(*c)).map(char::len_utf8).sum());
            return end + tail;
        }
    }
    word.len()
}
