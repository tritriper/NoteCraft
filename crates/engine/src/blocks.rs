//! What a session remembers about editing text blocks (US-L1-03, ADR 0019): the block ids of each
//! page version, the one selection, and the state that lets typing coalesce into one undo step.
//! None of it is written to disk.

use notecraft_model::Id;
use notecraft_store::Actor;

/// The most page versions whose block ids are remembered.
const TABLE_MAX: usize = 512;
/// The most block ids remembered in all (16 bytes each), so large pages keep fewer versions.
const TABLE_IDS_MAX: usize = 1 << 20;

/// Block ids by page version. A page version is a file path and the digest of its bytes, so the
/// ids come back when undo gives a version back, and are new when the bytes are new (a change made
/// outside the session).
#[derive(Debug, Default)]
pub(crate) struct BlockTable {
    entries: Vec<(String, String, Vec<Id>)>,
}

impl BlockTable {
    pub fn get(&self, path: &str, digest: &str) -> Option<&Vec<Id>> {
        self.entries.iter().rev().find(|(p, d, _)| p == path && d == digest).map(|(_, _, ids)| ids)
    }

    pub fn put(&mut self, path: &str, digest: &str, ids: Vec<Id>) {
        if let Some(at) = self.entries.iter().position(|(p, d, _)| p == path && d == digest) {
            self.entries.remove(at);
        }
        self.entries.push((path.to_string(), digest.to_string(), ids));
        // The newest version is always kept.
        let mut total: usize = self.entries.iter().map(|e| e.2.len()).sum();
        while self.entries.len() > 1 && (self.entries.len() > TABLE_MAX || total > TABLE_IDS_MAX) {
            total -= self.entries.remove(0).2.len();
        }
    }
}

/// The session's selection: a caret when `from == to`. Offsets are characters of the block's
/// inline Markdown source text. A window reads it (`Session::selection`) to draw the caret; only
/// commands change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub page: Id,
    pub block: Id,
    pub from: usize,
    pub to: usize,
}

/// The typing step that may still take more typing (SPEC 5.0.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Coalesce {
    pub page: Id,
    pub block: Id,
    /// Where the caret was left; typing continues only from there.
    pub caret: usize,
    pub at_ms: u64,
    /// Characters typed in the step so far.
    pub chars: usize,
    /// The length of the undo stack right after the step was recorded: the step is still the last.
    pub undo_len: usize,
}

/// Marks armed at a caret for the text typed next (SPEC §5.1.5): in memory only, nothing is
/// written until the text comes. A change of the caret, another command that changes something,
/// another client or a change of the file drops them.
#[derive(Debug, Clone)]
pub(crate) struct Armed {
    pub page: Id,
    pub block: Id,
    pub at: usize,
    /// The revision of the page they were armed in.
    pub rev: String,
    pub actor: Actor,
    /// Each mark by the name `text.toggleMark` takes, and whether the typed text gets it (`false`:
    /// the text around the caret has it and the typed text is to be without).
    pub marks: Vec<(&'static str, bool)>,
}

/// The editing state a failed command must not change.
#[derive(Debug, Clone, Default)]
pub(crate) struct EditState {
    pub selection: Option<Selection>,
    pub coalesce: Option<Coalesce>,
    pub armed: Option<Armed>,
}

/// What a `text.insert` tells the session about its undo step.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Typing {
    /// The step joins the previous typing step.
    pub merge: bool,
    pub page: Id,
    pub block: Id,
    /// Characters in the step, this one included.
    pub chars: usize,
    pub caret: usize,
    /// Where the caret stood after the typed characters, before a shortcut converted the block.
    pub typed_to: usize,
    /// The command also converted the block (a Markdown shortcut): the conversion is a step of
    /// its own and typing does not continue.
    pub converted: bool,
}

/// Longest pause between two typed pieces of one step.
pub(crate) const PAUSE_MS: u64 = 1_000;
/// A step that holds this many characters ends at the next word boundary.
pub(crate) const STEP_CHARS: usize = 20;

/// Whether `c` stays with the character before it in one cluster (an accent, a variation
/// selector, a skin tone, a joiner).
fn extends(c: char) -> bool {
    unicode_normalization::char::canonical_combining_class(c) != 0
        || matches!(c, '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}' | '\u{20E3}')
}

/// Where the cluster that ends at `at` starts (approximate grapheme clusters: a base character
/// with its accents, selectors and joined parts).
pub fn cluster_start(chars: &[char], at: usize) -> usize {
    let mut i = at.min(chars.len());
    while i > 0 {
        i -= 1;
        let c = chars.get(i).copied().unwrap_or(' ');
        if extends(c) && i > 0 {
            continue;
        }
        // A joiner glues the character before it to the one after it.
        if i > 0 && chars.get(i - 1) == Some(&'\u{200D}') {
            continue;
        }
        break;
    }
    i
}

/// Where the cluster that starts at `at` ends.
pub fn cluster_end(chars: &[char], at: usize) -> usize {
    let mut i = at;
    if i >= chars.len() {
        return chars.len();
    }
    i += 1;
    while let Some(c) = chars.get(i) {
        if extends(*c) || chars.get(i - 1) == Some(&'\u{200D}') {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Where a word before `at` starts: skip spaces, then the word.
pub(crate) fn word_start(chars: &[char], at: usize) -> usize {
    let mut i = at.min(chars.len());
    while i > 0 && chars.get(i - 1).is_some_and(|c| c.is_whitespace()) {
        i -= 1;
    }
    while i > 0 && chars.get(i - 1).is_some_and(|c| !c.is_whitespace()) {
        i -= 1;
    }
    i
}

/// Where a word after `at` ends: skip spaces, then the word.
pub(crate) fn word_end(chars: &[char], at: usize) -> usize {
    let mut i = at;
    while chars.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    while chars.get(i).is_some_and(|c| !c.is_whitespace()) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn clusters_keep_accents_and_joined_emoji_whole() {
        let c = chars("ae\u{301}b");
        assert_eq!(cluster_start(&c, 3), 1);
        assert_eq!(cluster_end(&c, 1), 3);
        let family = chars("\u{1F468}\u{200D}\u{1F469}x");
        assert_eq!(cluster_start(&family, 3), 0);
        assert_eq!(cluster_end(&family, 0), 3);
        assert_eq!((cluster_start(&c, 0), cluster_end(&c, 4)), (0, 4));
    }

    #[test]
    fn words_skip_spaces_first() {
        let c = chars("one two  three");
        assert_eq!(word_start(&c, 8), 4);
        assert_eq!((word_end(&c, 4), word_end(&c, 7)), (7, 14));
        assert_eq!((word_start(&c, 0), word_end(&c, 14)), (0, 14));
    }

    #[test]
    fn table_keeps_the_newest_and_is_bounded() {
        let mut t = BlockTable::default();
        for i in 0..TABLE_MAX + 5 {
            t.put("p", &i.to_string(), Vec::new());
        }
        assert!(t.get("p", "0").is_none());
        assert!(t.get("p", &(TABLE_MAX + 4).to_string()).is_some());
    }

    #[test]
    fn table_is_bounded_by_the_ids_it_holds_and_keeps_the_newest_version() {
        let mut t = BlockTable::default();
        let id = Id::from_bytes([1; 16]);
        for i in 0..20 {
            t.put("p", &i.to_string(), vec![id; TABLE_IDS_MAX / 4]);
        }
        assert!(t.get("p", "0").is_none());
        assert!(t.get("p", "19").is_some() && t.get("p", "18").is_some());
        // One page larger than the cap is still remembered: its blocks must keep their ids.
        t.put("p", "huge", vec![id; TABLE_IDS_MAX + 1]);
        assert!(t.get("p", "huge").is_some() && t.get("p", "19").is_none());
    }
}
