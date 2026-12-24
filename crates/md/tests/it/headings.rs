//! The top-level headings that address a page's sections (US-L1-12).

use notecraft_md::headings;

fn found(source: &str) -> Vec<(u8, String)> {
    headings(source).into_iter().map(|h| (h.level, h.text)).collect()
}

#[test]
fn only_top_level_headings_count_and_their_text_is_plain() {
    let source = "---\ntitle: x\n# not a heading\n---\n# **Bold** `code` [link](u)  \n\n> ## quoted\n\n- ## listed\n\n```\n## fenced\n```\n\n\
                  <details>\n<summary>More</summary>\n\n## hidden\n\n</details>\n\nSetext\n---\n\n#### Deep\n";
    assert_eq!(found(source), [(1, "Bold code link".to_string()), (2, "Setext".to_string()), (4, "Deep".to_string())]);
}

#[test]
fn a_span_is_the_whole_heading_lines_and_an_unclosed_toggle_hides_nothing() {
    let source = "\u{FEFF}<details>\r\n\r\n  ## A ##\r\n\r\nB\r\n===\r\nlast\r\n\r\n## end";
    let spans: Vec<&str> = headings(source).iter().map(|h| &source[h.span.clone()]).collect();
    assert_eq!(spans, ["  ## A ##\r\n", "B\r\n===\r\n", "## end"]);
}

#[test]
fn hostile_text_never_fails_and_spans_stay_in_order() {
    let pieces = ["#", " ", "\n", "\r", "<details>", "</details>", "<!--", "```", "---", "===", "é", "\u{FEFF}", "> ", "- ", "["];
    for seed in 0..3000usize {
        let source: String = (0..24).map(|i| pieces[(seed * 31 + i * (seed % 13 + 7)) % pieces.len()]).collect();
        let mut at = 0;
        for h in headings(&source) {
            assert!(h.span.start >= at && h.span.end <= source.len(), "{source:?}");
            assert!(source.is_char_boundary(h.span.start) && source.is_char_boundary(h.span.end), "{source:?}");
            at = h.span.end;
        }
    }
}

// Linear on large hostile pages: each of these took tens of seconds in release before the scan
// stopped re-reading the text for every toggle (review of US-L1-12). Pages may be 10 MiB.
#[test]
fn large_pages_of_toggles_or_headings_are_scanned_once() {
    let n = 40_000;
    let plain = format!("{}\n", "<details>x</details>".repeat(n));
    let leveled = format!("{}\n", "<details data-heading=\"2\">x</details>".repeat(n));
    let unclosed = "<details ".repeat(n * 2);
    let quoted = "<details a='\" ".repeat(n * 2);
    let nested = "<details \"' ".repeat(n * 2);
    let many: String = (0..n).map(|i| format!("## h{i}\n\n")).collect();
    for source in [&plain, &leveled, &unclosed, &quoted, &nested, &many] {
        let marks = notecraft_md::marks(source);
        let mut at = 0;
        for h in &marks {
            // Toggles on one line share that line's span, so starts only never go back.
            assert!(h.span.start >= at && h.span.start <= h.span.end && h.span.end <= source.len());
            at = h.span.start;
        }
    }
    assert_eq!(headings(&many).len(), n);
}

// Missing the level would let a section run over the toggle heading and replace it.
#[test]
fn a_toggle_heading_keeps_its_level_after_an_attribute_that_holds_angle_brackets() {
    for tag in ["title=\"x<y\" data-heading=\"2\"", "title='a>b' data-heading=2", "data-heading=\"2\" title=\"x<y\""] {
        let source = format!("## A\n\nold\n\n<details {tag}>\n<summary>B</summary>\n\nkeep\n</details>\n");
        let levels: Vec<_> = notecraft_md::marks(&source).iter().map(|h| (h.level, h.toggle)).collect();
        assert_eq!(levels, [(2, false), (2, true)], "{tag}");
    }
}
