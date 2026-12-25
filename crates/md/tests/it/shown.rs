//! What a reader sees of a block's text, and the mapping between the two (US-L1-14, AT-e, f).

use notecraft_md::{Shown, Side, pieces, shown};

use crate::Rng;

/// The shown text of every construct, with no Markdown sign left.
#[test]
fn the_shown_text_has_no_markdown_sign() {
    for (source, seen) in [
        ("**bold** *it* _it_ ~~gone~~ `code`", "bold it it gone code"),
        ("`` a`b `` and ` x `", "a`b and x"),
        ("[words](https://a.example \"t\") and [docs][1]", "words and docs"),
        ("\\* not a list \\\\ &amp; &nbsp;.", "* not a list \\ & \u{a0}."),
        ("<https://a.example/x> <a@b.example>", "https://a.example/x a@b.example"),
        ("one\\\ntwo  \nthree", "one\ntwo\nthree"),
        ("[**a `b`**](u)", "a b"),
    ] {
        assert_eq!(shown(source, "[1]: <https://a.example>\n").text(), seen, "{source:?}");
    }
    // A sign that is no format is a character.
    for plain in ["2 * 3 * 4", "a_b_c", "[ ]", "x > y", "a ` b"] {
        assert_eq!(shown(plain, "").text(), plain);
    }
}

#[test]
fn the_offset_to_type_at_keeps_the_format_and_leaves_code_and_links() {
    let at = |source: &str, p: usize| shown(source, "").typing(p);
    // After bold, italic and strikethrough: inside; before them: outside.
    assert_eq!(at("a **b** c", 3), 5);
    assert_eq!(at("a **b** c", 2), 2);
    assert_eq!(at("*b*", 1), 2);
    assert_eq!(at("~~b~~", 1), 3);
    // After code and links: outside.
    assert_eq!(at("`b` c", 1), 3);
    assert_eq!(at("[b](u) c", 1), 6);
    assert_eq!(at("<https://a.example>", 17), 19);
    assert_eq!(at("**`b`**", 1), 5);
    // At the start of the block: what follows, but never inside code or a link.
    assert_eq!(at("**b**", 0), 2);
    assert_eq!(at("`b`", 0), 0);
    assert_eq!(at("[b](u)", 0), 0);
    assert_eq!(at("\\* x", 0), 0);
}

const PIECES: &[&str] = &[
    "a",
    "word",
    " ",
    "\u{e9}",
    "e\u{301}",
    "\u{1f600}",
    "*",
    "**",
    "_",
    "~~",
    "`",
    "[",
    "]",
    "(u)",
    "](",
    "\\",
    "&",
    "amp;",
    "nbsp;",
    "<",
    ">",
    "https://a.example",
    "!",
    "#",
    "\n",
    "  \n",
];

fn check(source: &str, s: &Shown) {
    let n = s.len();
    assert_eq!(n, s.text().chars().count(), "{source:?}");
    let len = source.chars().count();
    let mut last = 0;
    for p in 0..=n {
        let (lo, hi, typing) = (s.to_source(p, Side::Before), s.to_source(p, Side::After), s.typing(p));
        assert!(last <= lo && lo <= hi && hi <= len, "{source:?} border {p}: {lo} {hi}");
        assert!(lo <= typing && typing <= hi, "{source:?} border {p}: {lo} {typing} {hi}");
        for offset in [lo, hi, typing] {
            assert_eq!(s.to_shown(offset), p, "{source:?} border {p} offset {offset}");
        }
        last = hi;
    }
    // Every offset of the source is at some border, in order.
    let mapped: Vec<usize> = (0..=len).map(|i| s.to_shown(i)).collect();
    assert!(mapped.windows(2).all(|w| w[0] <= w[1]) && mapped.last() == Some(&n), "{source:?} {mapped:?}");
    // The shown pieces between two borders join into the shown text.
    let chars: Vec<char> = s.text().chars().collect();
    let joined: String = (0..n).map(|p| chars[p]).collect();
    assert_eq!(joined, s.text());
    assert_eq!(s.runs().iter().map(|r| r.range.len()).sum::<usize>(), n, "{source:?}");
}

#[test]
fn every_shown_border_maps_to_a_source_offset_and_back() {
    let mut rng = Rng(0x0214);
    for _ in 0..6000 {
        let source: String = (0..rng.below(9)).map(|_| PIECES[rng.below(PIECES.len())]).collect();
        let s = shown(&source, "");
        check(&source, &s);
        // A text without markup is its own.
        let read: String = pieces(&source).iter().map(|p| p.text.as_str()).collect();
        if read == source && !source.contains("  \n") && !source.contains('<') {
            assert_eq!(s.text(), source);
        }
    }
    for unit in ["*", "**a** ", "[a](u)", "\\*", "&nbsp;", "`a` "] {
        let source = unit.repeat(20_000 / unit.len());
        check(&source, &shown(&source, ""));
    }
}

#[test]
fn a_block_too_long_to_be_read_is_shown_as_it_is_written() {
    let source = "**a** ".repeat(notecraft_md::INLINE_MAX / 6 + 1);
    let s = shown(&source, "");
    assert!(s.is_source() && s.text() == source);
    assert!(!shown("**a**", "").is_source());
}

#[test]
fn two_links_side_by_side_are_two_runs_and_bold_across_a_word_is_one() {
    let links: Vec<_> = shown("[ab](x)[c](y)<ab://d>", "").runs().iter().filter(|r| r.link).map(|r| r.range.clone()).collect();
    assert_eq!(links, [0..2, 2..3, 3..9]);
    assert_eq!(shown("**a\\*b**", "").runs().len(), 1);
}
