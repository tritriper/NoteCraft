//! US-L1-21: the limits of file-format §10 and §4.0 that the Markdown layer applies, each at the
//! limit and just past it.

use notecraft_md::frontmatter::{self, FenceState, FrontMatterError, MAX_BYTES, MAX_KEYS, MAX_LIST, Value};
use notecraft_md::{Code, Document, MAX_LINE_BYTES, TextError, TextKind, Wrap, read_code, read_container, render_text, write_code, write_container};

/// A page whose closing fence starts `at` bytes into the file.
fn front_matter(at: usize) -> String {
    let head = "---\nk: ";
    format!("{head}{}\n---\nbody\n", "v".repeat(at - head.len() - 1))
}

#[test]
fn front_matter_is_read_and_written_up_to_64_kib() {
    let fits = front_matter(MAX_BYTES);
    assert_eq!(frontmatter::fence_state(&fits), FenceState::Closed);
    let over = front_matter(MAX_BYTES + 1);
    assert_eq!(frontmatter::fence_state(&over), FenceState::TooLarge);
    assert_eq!(frontmatter::read_meta(&over), Err(FrontMatterError::TooLarge));

    // A key that brings the block to the limit is written; one byte more is refused.
    let line = "title: x\n".len();
    let room = front_matter(MAX_BYTES - line);
    assert!(frontmatter::set_key(&room, "title", Some("x")).is_ok());
    assert_eq!(frontmatter::set_key(&room, "title", Some("xx")), Err(FrontMatterError::TooLarge));
}

#[test]
fn a_block_with_one_line_past_64_kib_is_oversized_also_when_the_read_stops_in_it() {
    // What a scan reads of a page: its first 64 KiB and a little more.
    let head = format!("---\nid: x\nk: {}", "v".repeat(MAX_BYTES));
    assert_eq!(frontmatter::fence_state(&head), FenceState::TooLarge);
}

#[test]
fn front_matter_holds_up_to_1000_keys() {
    let page = |keys: usize| format!("---\n{}---\n", (0..keys).map(|i| format!("k{i}: 1\n")).collect::<String>());
    assert_eq!(frontmatter::fence_state(&page(MAX_KEYS)), FenceState::Closed);
    assert_eq!(frontmatter::fence_state(&page(MAX_KEYS + 1)), FenceState::TooLarge);
    assert!(frontmatter::set_key(&page(MAX_KEYS - 1), "title", Some("x")).is_ok());
    assert_eq!(frontmatter::set_key(&page(MAX_KEYS), "title", Some("x")), Err(FrontMatterError::TooLarge));
}

#[test]
fn a_list_value_over_1000_items_stays_raw() {
    let value = |n: usize| {
        let text = format!("---\nk: [{}]\n---\n", vec!["a"; n].join(","));
        frontmatter::read_entries(&text).unwrap().remove(0).value
    };
    assert!(matches!(value(MAX_LIST), Value::List(_)));
    assert_eq!(value(MAX_LIST + 1), Value::Raw);
}

#[test]
fn a_line_over_1_mib_is_kept_as_raw_text() {
    let line = |n: usize| "a".repeat(n);
    for (text, modelled) in [(line(MAX_LINE_BYTES), true), (line(MAX_LINE_BYTES + 1), false)] {
        let source = format!("{text}\n");
        let doc = Document::parse(&source);
        assert_eq!(doc.text_block(0).is_some(), modelled);
        assert_eq!(doc.write(), source);
        assert_eq!(render_text(TextKind::Paragraph, &text).is_ok(), modelled);
    }
    assert_eq!(render_text(TextKind::Paragraph, &line(MAX_LINE_BYTES + 1)), Err(TextError::LineTooLong));
    let item = |n: usize| format!("- {}\n", line(n));
    assert!(Document::parse(&item(MAX_LINE_BYTES - 2)).list_items(0).is_some());
    assert!(Document::parse(&item(MAX_LINE_BYTES - 1)).list_items(0).is_none());
}

#[test]
fn quotes_toggles_and_code_with_a_line_over_1_mib_are_raw_text_and_none_is_written() {
    let long = "a".repeat(MAX_LINE_BYTES + 1);
    assert!(read_container(&format!("> {long}")).is_none());
    assert!(read_container(&format!("<details>\n<summary>t</summary>\n\n{long}\n\n</details>")).is_none());
    assert!(read_code(&format!("```\n{long}\n```")).is_none());
    assert_eq!(write_code(&Code { language: String::new(), code: long.clone() }, None), Err(TextError::LineTooLong));
    assert_eq!(write_container(&Wrap::Quote, &long, None), Err(TextError::LineTooLong));
    let fits = "a".repeat(MAX_LINE_BYTES - 2);
    assert!(read_container(&format!("> {fits}")).is_some());
    assert!(read_code(&format!("```\n{fits}\n```")).is_some());
}

#[test]
fn lists_nest_32_levels_and_deeper_is_raw_text() {
    let list = |levels: usize| (0..levels).map(|d| format!("{}- x\n", "  ".repeat(d))).collect::<String>();
    assert!(Document::parse(&list(32)).list_items(0).is_some());
    let deep = list(33);
    let doc = Document::parse(&deep);
    assert!(doc.list_items(0).is_none());
    assert_eq!(doc.write(), deep);
}

#[test]
fn a_block_over_64_kib_is_oversized_wherever_the_read_is_cut() {
    for eol in ["\n", "\r\n"] {
        let filler = format!("description_of_item_0001: x{eol}");
        let count = (MAX_BYTES - 80) / filler.len();
        // Each padding moves the lines under test to other places around the limit.
        for pad in 0..80 {
            let mut text = format!("---{eol}{}: x{eol}{}", "p".repeat(pad + 1), filler.repeat(count));
            for line in ["clé_é€: valeur €", "  - continued", "# comment", "", "other_key:", "last: x"] {
                text.push_str(&format!("{line}{eol}"));
            }
            text.push_str(&format!("{}---{eol}body{eol}", filler.repeat(3)));
            assert_eq!(frontmatter::fence_state(&text), FenceState::TooLarge);
            // A scan reads only the start: its first 64 KiB and a few bytes, cut anywhere, inside a
            // character too.
            for cut in MAX_BYTES + 1..=MAX_BYTES + 12 {
                let head = String::from_utf8_lossy(&text.as_bytes()[..cut]);
                assert_eq!(frontmatter::fence_state(&head), FenceState::TooLarge, "{eol:?}, padding {pad}, cut at {cut}");
            }
        }
    }
    // A divider and one endless paragraph is still a divider.
    let prose = format!("---\n\n{}", "word ".repeat(MAX_BYTES / 4));
    assert_eq!(frontmatter::fence_state(&prose), FenceState::Absent);
}
