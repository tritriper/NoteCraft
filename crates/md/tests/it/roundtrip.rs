//! US-L1-11 acceptance, md level: a hand-edited file reads back with its unknown parts as raw
//! blocks and writes back byte-identical (AT-L1-11-a), and editing one paragraph changes only
//! that paragraph's lines (AT-L1-11-c).

use notecraft_md::{BlockKind, Document};

/// A hand-edited file and the pieces of it NoteCraft does not map: each must sit inside a raw
/// block (`Other` or `Html`).
struct Hand {
    name: &'static str,
    text: &'static str,
    raw: &'static [&'static str],
}

const HAND_EDITED: &[Hand] = &[
    Hand {
        name: "footnote definition",
        text: "Text with a note[^1].\n\n[^1]: The footnote\n    continues here.\n\nAfter.\n",
        raw: &["[^1]: The footnote"],
    },
    Hand { name: "html block", text: "<div class=\"x\">\n  <b>raw</b>\n</div>\n\nafter\n", raw: &["<div class=\"x\">"] },
    Hand { name: "display math", text: "Before\n\n$$\nx^2 + y^2 = z^2\n$$\n\nAfter\n", raw: &["$$\nx^2 + y^2"] },
    Hand {
        name: "link reference definitions",
        text: "See [site][s].\n\n[s]: https://example.com/  \"Site\"\n[t]: <https://example.org>\n\nEnd\n",
        raw: &["[s]: https://example.com/", "[t]: <https://example.org>"],
    },
    // Setext headings 1 and 2 are mapped as headings since US-L1-03 (they are no longer raw).
    Hand { name: "setext headings", text: "Title\n=====\n\nSub\n---\n\nbody\n", raw: &[] },
    Hand {
        name: "html comment and script",
        text: "<!-- a comment -->\n\ntext\n\n<script>alert(1)</script>\n",
        raw: &["<!-- a comment -->", "<script>"],
    },
    Hand {
        name: "everything at once, CRLF, BOM, trailing spaces, no final newline",
        text: "\u{feff}---\r\ntitle: X  \r\nunknown: {a: 1}\r\n---\r\nPara with trailing   \r\nsecond  \r\n\r\n[^n]: note\r\n\r\n$$\r\nm\r\n$$\r\n\r\n[r]: /x\r\n\r\nlast line",
        raw: &["[^n]: note", "$$\r\nm", "[r]: /x"],
    },
];

/// Accepted variants of file-format §4.5: they stay mapped blocks and are written back untouched.
const ODD_LISTS: &str = "+ plus\n+ more\n\n* star\n*   wide\n\n1) paren\n2) two\n\n7. seven\n8. eight\n\n-   spaced\n";

#[test]
fn at_l1_11_a_hand_edited_files_round_trip_byte_identically_and_unknown_parts_are_raw_blocks() {
    for hand in HAND_EDITED {
        let doc = Document::parse(hand.text);
        assert_eq!(doc.write(), hand.text, "{}: changed on round trip", hand.name);
        for snippet in hand.raw {
            let at = hand.text.find(snippet).unwrap_or_else(|| panic!("{}: fixture lacks {snippet:?}", hand.name));
            let block = doc.blocks().iter().find(|b| b.span.start <= at && at < b.span.end);
            let kind = block.map(|b| b.kind);
            assert!(matches!(kind, Some(BlockKind::Other | BlockKind::Html)), "{}: {snippet:?} is in {kind:?}, not a raw block", hand.name);
        }
        for (end, _) in hand.text.char_indices() {
            let cut = &hand.text[..end];
            assert_eq!(Document::parse(cut).write(), cut, "{}: prefix of {end} bytes", hand.name);
        }
    }
}

#[test]
fn blocks_hold_their_original_text_and_never_overlap() {
    for hand in HAND_EDITED {
        let doc = Document::parse(hand.text);
        let mut at = 0;
        for (i, b) in doc.blocks().iter().enumerate() {
            assert!(b.span.start >= at, "{}: block {i} overlaps the one before", hand.name);
            at = b.span.end;
            assert_eq!(doc.block_text(i), hand.text.get(b.span.clone()), "{}", hand.name);
        }
    }
}

#[test]
fn a_bom_before_front_matter_does_not_hide_it() {
    let doc = Document::parse("\u{feff}---\ntitle: X\n---\nbody\n");
    assert_eq!(doc.blocks().first().map(|b| b.kind), Some(BlockKind::FrontMatter));
    assert_eq!(doc.write(), "\u{feff}---\ntitle: X\n---\nbody\n");
}

#[test]
fn accepted_list_variants_stay_lists_and_round_trip() {
    let doc = Document::parse(ODD_LISTS);
    assert_eq!(doc.write(), ODD_LISTS);
    assert!(doc.blocks().iter().all(|b| b.kind == BlockKind::List), "{:?}", doc.blocks());
}

/// Lines of `text`, each with its terminator.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

const HAND_FORMATTED: &str = "---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\ntitle: Hand made\nunknown: [a,   b]\n---\n\n# Heading   with  spaces\n\nFirst paragraph,\nover two lines   \nwith trailing spaces.\n\n*   odd bullet\n*   another\n\nSetext\n======\n\nLast paragraph.\n";

#[test]
fn at_l1_11_c_replacing_one_paragraph_changes_only_its_lines() {
    let mut doc = Document::parse(HAND_FORMATTED);
    let index =
        (0..doc.blocks().len()).find(|&i| doc.block_text(i).is_some_and(|t| t.starts_with("First paragraph"))).expect("the paragraph is a block");
    assert_eq!(doc.blocks()[index].kind, BlockKind::Paragraph);
    let first = HAND_FORMATTED[..doc.blocks()[index].span.start].matches('\n').count();
    let old_lines = doc.block_text(index).map_or(0, |t| lines(t).len());
    assert!(doc.replace_block(index, "Replaced paragraph\nnow three\nlines long."));
    let after = doc.write();

    let (old, new) = (lines(HAND_FORMATTED), lines(&after));
    assert_eq!(old[..first], new[..first], "lines before the paragraph are untouched");
    assert_eq!(old[first + old_lines..], new[first + 3..], "lines after the paragraph are untouched");
    assert_eq!(&new[first..first + 3], ["Replaced paragraph\n", "now three\n", "lines long.\n"]);
    assert_eq!(old.len() - old_lines + 3, new.len());
}

#[test]
fn replacing_a_raw_block_leaves_its_neighbours_alone() {
    let text = "intro\n\n[r]: /x\n\n[^n]: note\n\nend\n";
    let mut doc = Document::parse(text);
    let i = (0..doc.blocks().len()).find(|&i| doc.block_text(i).is_some_and(|t| t.starts_with("[r]"))).expect("raw block");
    assert!(doc.replace_block(i, "[r]: /y"));
    assert_eq!(doc.write(), "intro\n\n[r]: /y\n\n[^n]: note\n\nend\n");
}

#[test]
fn a_replacement_in_a_crlf_block_is_written_with_crlf() {
    let mut doc = Document::parse("one\r\n\r\ntwo\r\n");
    assert!(doc.replace_block(0, "new\nlines"));
    assert_eq!(doc.write(), "new\r\nlines\r\n\r\ntwo\r\n");
    let mut doc = Document::parse("one\r\n\r\ntwo\r\n");
    assert!(doc.replace_block(0, "new\r\nlines"));
    assert_eq!(doc.write(), "new\r\nlines\r\n\r\ntwo\r\n");
    let mut lf = Document::parse("one\n\ntwo\n");
    assert!(lf.replace_block(0, "a\nb"));
    assert_eq!(lf.write(), "a\nb\n\ntwo\n");
}
