//! AT-L0-14-a: a corpus of 200 varied Markdown files, each read and written back unchanged, is
//! byte-identical. The corpus is generated here (our own work, deterministic), so line endings
//! never depend on a checkout's conversion settings.

mod containers;
mod headings;
mod html;
mod inline;
mod limits;
mod links;
mod lists;
mod media;
mod reader;
mod roundtrip;
mod shown;
mod tables;
mod text;
mod typed;
mod untouched;

use notecraft_md::{BlockKind, Document};

/// Small deterministic generator (no dependency, same corpus on every platform).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const FRAGMENTS: &[&str] = &[
    "# Title\n",
    "## Section two\n",
    "### Third level ###\n",
    "Setext heading\n==============\n",
    "#### Four\n",
    "####### seven\n",
    "#\n",
    "## \n",
    "# closing ## ##\n",
    "&nbsp;\n",
    "\\# escaped\n",
    "Multi\nline\nsetext\n===\n",
    "Setext two\n----------\n",
    "A paragraph with **bold**, *italic*, ~~strike~~ and `code`.\n",
    "A paragraph with a hard break  \nafter two spaces, and one\\\nafter a backslash.\n",
    "Trailing spaces here   \n",
    "- one\n- two\n  - nested\n    - deeper\n- three\n",
    "* star bullet\n* another\n",
    "+ plus bullet\n+ another\n",
    "1. first\n2. second\n   1. child\n3. third\n",
    "1) paren one\n2) paren two\n",
    "7. starts at seven\n8. next\n",
    "- [ ] open task\n- [x] done task\n  - [ ] child task\n",
    "| a | b |\n|---|:-:|\n| 1 | 2 |\n| long cell | `x` |\n",
    "a | b\n--|--\n1 | 2\n",
    "```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n",
    "~~~\ntilde fence\n~~~\n",
    "````md\n```\ninner fence\n```\n````\n",
    "```\nunclosed fence\nstill code\n",
    "    indented code\n    more\n",
    "> a quote\n> over two lines\n",
    "> quote\n>\n> - with a list\n> - and more\n",
    "> [!NOTE]\n> A note callout.\n",
    "> [!WARNING] \u{26a0}\u{fe0f}\n> A warning with an emoji.\n",
    "> [!TIP]\n> Tip\n>\n> second paragraph\n",
    "---\n",
    "___\n",
    "***\n",
    "<details>\n<summary>Toggle</summary>\n\nHidden **content**.\n\n</details>\n",
    "<details data-heading=\"2\">\n<summary>Heading toggle</summary>\n\n- item\n\n</details>\n",
    "<div class=\"x\">\n  raw <b>html</b>\n</div>\n",
    "<!-- a comment -->\n",
    "![alt text](../attachments/k3f9x2ab-storyboard.png \"a caption\")\n",
    "[storyboard.pdf](../attachments/x81kq3tv-storyboard.pdf)\n",
    "[Shot list](shot-list-7hq2m0zc/database.md \"notecraft:view p0d4s9w1\")\n",
    "[Default view](tasks-1abc/database.md \"notecraft:view\")\n",
    "A link [text](https://example.com/a_b_(c) \"title\") and <https://example.org> and https://bare.example.\n",
    "[ref]: https://example.com/ref \"Ref\"\n",
    "Use [ref] and [another][ref] here.\n",
    "Footnote[^1] text.\n\n[^1]: The note.\n",
    "Unicode: caf\u{e9}, \u{65e5}\u{672c}\u{8a9e}, \u{1f600}, e\u{301}, \u{202e}rtl\n",
    "Emphasis edge: ***both***, _under_, __dunder__, a*b*c, 2 * 3 * 4, snake_case_name\n",
    "Escapes: \\* \\_ \\# \\[ \\] \\\\ &amp; &lt;\n",
    "Tabs\tinside\ta\tparagraph\n",
    "\t- tab indented item\n",
    "- item\n\n  loose continuation\n\n- next\n",
    "$$ math-ish $$ and {{template}} and :emoji: and @mention #tag\n",
    "Term\n: definition-like line\n",
    "<script>alert(1)</script>\n",
    "\u{a0}\u{a0}non-breaking spaces\n",
    "\\\n",
    "    \n",
    "  indented paragraph\n",
    "   ## indented heading\n",
    " - indented\n - list\n",
    "  > indented quote\n",
    "  ```\n  indented fence\n  ```\n",
    " | a |\n |---|\n",
    "   <div>\n   </div>\n",
    "  ***\n",
    "\n    code after a blank line\n",
    "\tcode after a tab\n",
];

const FRONT_MATTERS: &[&str] = &[
    "---\nid: k3f9x2ab\ntitle: Hello\n---\n",
    "---\nid: \"a: b\"\nlist:\n  - one\n  - two\nunknown: {x: 1}\n---\n\n",
    "---\n---\n",
    "---\ntitle: never closed\n",
    "--- \nnot front matter\n---\n",
];

const SEPARATORS: &[&str] = &["\n", "\n\n", "\n\n\n", "  \n", "\n \n", "\t\n"];

fn generate(index: usize) -> String {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ (index as u64).wrapping_mul(0x1000_0000_01b3));
    let mut text = String::new();
    if rng.below(4) == 0 {
        text.push_str(FRONT_MATTERS[rng.below(FRONT_MATTERS.len())]);
    }
    for _ in 0..1 + rng.below(12) {
        text.push_str(FRAGMENTS[rng.below(FRAGMENTS.len())]);
        text.push_str(SEPARATORS[rng.below(SEPARATORS.len())]);
    }
    match rng.below(6) {
        0 => text.truncate(text.trim_end_matches(['\n', ' ', '\t']).len()), // no final newline
        1 => text.push_str("\n\n\n"),
        2 => text.insert_str(0, "\n\n"),
        _ => {}
    }
    match index % 4 {
        1 => text.replace('\n', "\r\n"),
        2 => text.replace('\n', "\r\n").replacen("\r\n", "\n", 1 + rng.below(3)), // mixed endings
        3 if rng.below(2) == 0 => text.replace('\n', "\r"),
        _ => text,
    }
}

fn corpus() -> Vec<String> {
    let mut files: Vec<String> = (0..200).map(generate).collect();
    // Fixed edge cases that must stay in the corpus.
    files[0] = String::new();
    files[1] = "\n".to_owned();
    files[2] = "\u{feff}# BOM first\n".to_owned();
    files[3] = "no newline at all".to_owned();
    files
}

#[test]
fn corpus_is_varied() {
    let files = corpus();
    assert_eq!(files.len(), 200);
    let unique: std::collections::HashSet<&String> = files.iter().collect();
    assert!(unique.len() >= 190, "corpus too repetitive: {} distinct", unique.len());
    assert!(files.iter().filter(|f| f.contains("\r\n")).count() >= 40);
    assert!(files.iter().filter(|f| f.contains("\r\n") && f.contains("\n\n")).count() >= 1);
    assert!(files.iter().filter(|f| !f.ends_with('\n')).count() >= 20);
}

#[test]
fn every_corpus_file_round_trips_byte_identically() {
    for (i, text) in corpus().iter().enumerate() {
        let doc = Document::parse(text);
        assert_eq!(&doc.write(), text, "corpus file {i} changed on round trip: {text:?}");
    }
}

#[test]
fn every_prefix_round_trips() {
    // Hostile input: a file cut anywhere.
    for text in corpus().iter().take(40) {
        for (end, _) in text.char_indices() {
            let cut = &text[..end];
            assert_eq!(Document::parse(cut).write(), cut);
        }
    }
}

#[test]
fn blocks_are_ordered_in_bounds_and_cover_the_block_forms() {
    let mut seen = std::collections::HashSet::new();
    for text in corpus() {
        let doc = Document::parse(&text);
        let mut at = 0;
        for block in doc.blocks() {
            assert!(block.span.start >= at && block.span.start <= block.span.end);
            assert!(block.span.end <= text.len());
            assert!(text.is_char_boundary(block.span.start) && text.is_char_boundary(block.span.end));
            at = block.span.end;
            seen.insert(block.kind);
        }
    }
    for kind in [
        BlockKind::FrontMatter,
        BlockKind::Paragraph,
        BlockKind::Heading,
        BlockKind::List,
        BlockKind::Quote,
        BlockKind::Callout,
        BlockKind::Code,
        BlockKind::Divider,
        BlockKind::Table,
        BlockKind::Html,
        BlockKind::Toggle,
    ] {
        assert!(seen.contains(&kind), "no {kind:?} block found in the corpus");
    }
}

#[test]
fn an_edited_block_changes_only_its_own_text() {
    let text = "# Title\r\n\r\nkeep   this  \r\n\r\n- a\r\n-   b\r\n";
    let mut doc = Document::parse(text);
    let index = doc.blocks().iter().position(|b| b.kind == BlockKind::Heading);
    assert_eq!(index, Some(0));
    assert!(doc.replace_block(0, "# New title"));
    assert_eq!(doc.write(), "# New title\r\n\r\nkeep   this  \r\n\r\n- a\r\n-   b\r\n");
    assert!(!doc.replace_block(99, "x"));
}
