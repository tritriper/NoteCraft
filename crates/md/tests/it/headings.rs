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
