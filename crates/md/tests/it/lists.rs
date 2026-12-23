//! US-L1-04: lists and to-dos in the file (file-format §4.5 and §8), their round trip and the
//! hostile inputs of the list reader.

use notecraft_md::{BlockKind, Document, ListItem, ListKind, TextBlock, TextKind, render_list, rewrite_list};

fn item(depth: u8, kind: ListKind, text: &str) -> ListItem {
    ListItem { depth, kind, text: text.to_string() }
}

fn bullet(depth: u8, text: &str) -> ListItem {
    item(depth, ListKind::Bulleted, text)
}

fn items(source: &str) -> Option<Vec<ListItem>> {
    let doc = Document::parse(source);
    doc.list_items(0)
}

#[test]
fn star_bullets_paren_numbers_and_nested_todos_are_read_and_left_as_they_are() {
    let source = "* one\n*   two\n    * [ ] sub\n    * [X] done\n\n7) seven\n8) eight\n";
    let doc = Document::parse(source);
    assert_eq!(doc.write(), source);
    assert_eq!(
        doc.list_items(0),
        Some(vec![bullet(0, "one"), bullet(0, "two"), item(1, ListKind::Todo(false), "sub"), item(1, ListKind::Todo(true), "done"),])
    );
    assert_eq!(doc.list_items(1), Some(vec![item(0, ListKind::Numbered, "seven"), item(0, ListKind::Numbered, "eight")]));
}

#[test]
fn a_crlf_list_is_read_and_kept() {
    let source = "- a\r\n  more\r\n  - [x] b\r\n\r\nafter\r\n";
    let doc = Document::parse(source);
    assert_eq!(doc.write(), source);
    assert_eq!(doc.list_items(0), Some(vec![bullet(0, "a\nmore"), item(1, ListKind::Todo(true), "b")]));
}

#[test]
fn a_list_is_written_canonically_numbered_from_one_with_children_indented() {
    let list = [
        item(0, ListKind::Numbered, "a"),
        item(1, ListKind::Numbered, "b"),
        item(1, ListKind::Numbered, "c"),
        item(2, ListKind::Todo(false), "d"),
        item(0, ListKind::Numbered, "e"),
    ];
    assert_eq!(render_list(&list).unwrap(), "1. a\n   1. b\n   2. c\n      - [ ] d\n2. e");
}

/// Numbers from 10 up are one column wider, so their children are indented one more.
#[test]
fn every_list_that_is_written_reads_back_the_same() {
    let mut long: Vec<ListItem> = (0..12).map(|i| item(0, ListKind::Numbered, &format!("n{i}"))).collect();
    long.push(item(1, ListKind::Bulleted, "child of twelve"));
    let cases: Vec<Vec<ListItem>> = vec![
        long,
        vec![bullet(0, "")],
        vec![bullet(0, "a"), bullet(0, ""), bullet(0, "b")],
        vec![bullet(0, "a"), bullet(1, ""), bullet(2, "")],
        vec![item(0, ListKind::Todo(false), ""), item(0, ListKind::Todo(true), "")],
        vec![item(0, ListKind::Numbered, ""), item(0, ListKind::Numbered, "x")],
    ];
    for list in cases {
        let source = render_list(&list).unwrap_or_else(|e| panic!("{list:?}: {e:?}"));
        let doc = Document::parse(&format!("{source}\n"));
        assert_eq!((doc.len(), doc.list_items(0)), (1, Some(list)), "{source:?}");
    }
}

#[test]
fn item_text_that_would_read_as_something_else_is_escaped_and_reads_back() {
    let texts = [
        "# x", "- x", "* x", "+ x", "1. x", "1) x", "> x", "[ ] x", "[x] y", "[X]", "\\[ ] x", "--", "- -", "\\--", "***", "___", "```", " lead",
        "\ttab", "&nbsp;", "a\n- b", "a\n===", "a\n---", "trail  ", "&#32;x", "\\# x", "| a |",
    ];
    for text in texts {
        for kind in [ListKind::Bulleted, ListKind::Numbered, ListKind::Todo(false)] {
            let list = vec![item(0, kind, text), item(0, kind, "after")];
            let source = render_list(&list).unwrap_or_else(|e| panic!("{text:?} {kind:?}: {e:?}"));
            let doc = Document::parse(&format!("{source}\n"));
            assert_eq!((doc.len(), doc.list_items(0)), (1, Some(list)), "{source:?}");
        }
    }
}

#[test]
fn forms_the_model_cannot_hold_stay_raw() {
    for source in [
        "- a\n\n  second paragraph\n",
        "- a\n\n      code\n",
        "- ```\n  code\n  ```\n",
        "- > quote\n",
        "- # heading\n",
        "- a\n  ===\n",
        "- <div>x</div>\n",
        "- ***\n- b\n",
        "- ![img](x.png)\n",
        "1. [ ] numbered to-do\n",
        "- [a]: /x\n",
        "- a\n\n  [r]: /x\n",
        "- | a |\n  |---|\n",
        "- - a\n\n  b\n",
        "- a\n  - b\n\n  [r]: /x\n- c\n",
        "- a\n  - b\n\n  [r]: /x\n",
    ] {
        let doc = Document::parse(source);
        assert_eq!(doc.kind(0), Some(BlockKind::List), "{source:?}");
        assert_eq!(doc.list_items(0), None, "{source:?}");
        assert_eq!(doc.write(), source);
    }
}

#[test]
fn a_paragraph_after_a_list_that_starts_like_a_number_is_escaped() {
    let mut doc = Document::parse("- a\n\nold\n");
    doc.set_text_block(1, TextKind::Paragraph, "1. not a list").unwrap();
    let written = doc.write();
    assert_eq!(written, "- a\n\n1\\. not a list\n");
    assert_eq!(Document::parse(&written).text_block(1), Some(TextBlock { kind: TextKind::Paragraph, text: "1. not a list".into() }));
}

/// A blank line at the end of a list belongs to the gap, so replacing the list keeps it.
#[test]
fn replacing_a_list_keeps_the_blank_line_before_the_next_block() {
    let mut doc = Document::parse("- a\n\n\ntail\n");
    assert!(doc.replace_block(0, "- b"));
    assert_eq!(doc.write(), "- b\n\n\ntail\n");
}

#[test]
fn a_thousand_levels_and_a_hundred_thousand_items_are_read_without_trouble() {
    let deep: String = (0..1000).map(|d| format!("{}- x\n", "  ".repeat(d))).collect();
    let doc = Document::parse(&deep);
    assert_eq!(doc.write(), deep);
    assert_eq!(doc.list_items(0), None, "deeper than 32 levels is kept as it is");
    let one_line = format!("{}x\n", "- ".repeat(1000));
    assert_eq!(Document::parse(&one_line).list_items(0), None);
    let at_limit: String = (0..32).map(|d| format!("{}- x\n", "  ".repeat(d))).collect();
    assert_eq!(items(&at_limit).map(|i| i.len()), Some(32));

    let wide = "- [ ] item\n".repeat(100_000);
    let doc = Document::parse(&wide);
    let list = doc.list_items(0).unwrap();
    assert_eq!(list.len(), 100_000);
    let written = render_list(&list).unwrap();
    assert_eq!(format!("{written}\n"), wide);
}

#[test]
fn hostile_list_shapes_never_panic_and_round_trip() {
    const PIECES: [&str; 19] =
        ["- ", "* ", "1. ", "10) ", "[ ] ", "[x]", "  ", "\t", "\n", "\r\n", "\r", "#", ">", "a", "\\", "---", "```", "&nbsp;", "[r]: /x\n"];
    let mut seed: u64 = 0x1157_1234_abcd_ef01;
    let mut next = move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for _ in 0..20000 {
        let n = next() % 14;
        let source: String = (0..n).map(|_| PIECES[next() % PIECES.len()]).collect();
        let doc = Document::parse(&source);
        assert_eq!(doc.write(), source);
        for pos in 0..doc.len() {
            let Some(list) = doc.list_items(pos) else { continue };
            let written = render_list(&list).unwrap_or_else(|e| panic!("{source:?} is read but cannot be written: {e:?}"));
            let definitions = |s: &str| s.matches("[r]: /x").count();
            assert_eq!(definitions(&written), definitions(doc.block_text(pos).unwrap()), "{source:?} -> {written:?}");
            // Rewritten from its own source, with one item changed, it reads back too.
            let mut patched: Vec<(ListItem, Option<(usize, usize)>)> = list.iter().cloned().enumerate().map(|(i, x)| (x, Some((0, i)))).collect();
            let at = next() % patched.len();
            patched[at].0.text = "z".to_string();
            let expected: Vec<ListItem> = patched.iter().map(|p| p.0.clone()).collect();
            let kept = rewrite_list(&[doc.block_text(pos).unwrap()], &patched).unwrap_or_else(|e| panic!("{source:?}: {e:?}"));
            let again = Document::parse(&format!("{kept}\n"));
            let read: Vec<ListItem> = (0..again.len()).filter_map(|p| again.list_items(p)).flatten().collect();
            assert_eq!(read, expected, "{source:?} -> {kept:?}");
            {
                let again = Document::parse(&format!("{written}\n"));
                let read: Vec<ListItem> = (0..again.len()).filter_map(|p| again.list_items(p)).flatten().collect();
                assert_eq!(read, list, "{source:?} -> {written:?}");
            }
        }
    }
}
