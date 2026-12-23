//! A change to one block leaves every other block's source bytes as they were, the first line's
//! indentation included (file-format.md §8, minimal rewrite).

use notecraft_md::{BlockKind, Document, TextKind};

/// One block of every kind, without indentation.
const BLOCKS: &[&str] = &[
    "plain text\nsecond line",
    "## Heading",
    "Setext\n===",
    "- one\n- two",
    "1. one\n2. two",
    "- [ ] task",
    "> quote",
    "> [!NOTE]\n> callout",
    "```\ncode\n```",
    "~~~\ncode",
    "***",
    "| a | b |\n|---|---|\n| 1 | 2 |",
    "<div>\nraw\n</div>",
    "<details>\n<summary>t</summary>\n</details>",
    "<!-- comment -->",
    "[ref]: /url",
    "[^n]: note",
    "$$\nx\n$$",
    "#### deep",
];

const INDENTED_CODE: &[&str] = &["    code", "    code\n        more", "\tcode"];

/// Every block, with its first line indented by 0 to 3 spaces, and the indented code blocks.
fn targets() -> Vec<String> {
    let indented = BLOCKS.iter().flat_map(|b| (0..=3).map(move |n| format!("{}{b}", " ".repeat(n))));
    indented.chain(INDENTED_CODE.iter().map(|c| (*c).to_string())).collect()
}

/// Changes a neighbour of the block at position `at`.
type Change = (&'static str, fn(&mut Document, usize) -> bool);

const CHANGES: &[Change] = &[
    ("insert before", |d, at| d.insert_block(at, BlockKind::Paragraph, "new")),
    ("insert after", |d, at| d.insert_block(at + 1, BlockKind::Paragraph, "new")),
    ("delete before", |d, at| at > 0 && d.remove_block(at - 1)),
    ("delete after", |d, at| d.remove_block(at + 1)),
    ("change before", |d, at| at > 0 && d.replace_block(at - 1, "changed")),
    ("change after", |d, at| d.replace_block(at + 1, "changed")),
];

#[test]
fn a_change_to_a_neighbour_keeps_the_bytes_of_an_indented_block() {
    for target in targets() {
        for first in [false, true] {
            for eol in ["\n", "\r\n"] {
                let target = target.replace('\n', eol);
                let head = if first { String::new() } else { format!("before{eol}{eol}") };
                let source = format!("{head}{target}{eol}{eol}after{eol}");
                let at = usize::from(!first);
                for (name, change) in CHANGES {
                    let mut doc = Document::parse(&source);
                    // An unclosed fence takes the rest of the file: it has no block after it.
                    if (first && name.ends_with("before") && *name != "insert before") || (doc.len() <= at + 1 && name.ends_with("after")) {
                        continue;
                    }
                    assert!(change(&mut doc, at), "{name}: {source:?}");
                    let out = doc.write();
                    let found = out.match_indices(&target).any(|(i, _)| i == 0 || out[..i].ends_with('\n'));
                    assert!(found, "{name}: {source:?} became {out:?}");
                }
            }
        }
    }
}

/// An indented block right after a list, a quote or a fence, with no blank line between.
#[test]
fn the_indentation_is_kept_after_a_block_that_touches_it() {
    for before in ["- item", "> quote", "```\nx\n```", "# h", "***", "| a |\n|---|"] {
        for target in [" # h", " ***", " ```\nx\n```", " <div>\n</div>"] {
            let source = format!("{before}\n{target}\n");
            let mut doc = Document::parse(&source);
            assert_eq!(doc.len(), 2, "{source:?}");
            assert!(doc.insert_block(1, BlockKind::Paragraph, "new"));
            assert_eq!(doc.write(), format!("{before}\n\nnew\n\n{target}\n"), "{source:?}");
        }
    }
}

#[test]
fn the_text_of_an_indented_paragraph_or_heading_has_no_indentation() {
    for source in ["plain", "## Heading", "Setext\n===", "&nbsp;", "\\- not a list"] {
        let want = Document::parse(&format!("{source}\n")).text_block(0);
        assert!(want.is_some());
        for n in 1..=3 {
            let indented = format!("{}{source}\n", " ".repeat(n));
            assert_eq!(Document::parse(&indented).text_block(0), want, "{indented:?}");
        }
    }
}

/// An edited block is written anew; the new block before an indented one is not indented with it.
#[test]
fn a_block_put_first_does_not_take_the_next_blocks_indentation() {
    let mut doc = Document::parse("    code\n");
    assert!(doc.insert_text_block(0, TextKind::Paragraph, "new").is_ok());
    assert_eq!(doc.write(), "new\n\n    code\n");
    assert_eq!(doc.kind(0), Some(BlockKind::Paragraph));
    assert_eq!(Document::parse(&doc.write()).kind(1), Some(BlockKind::Code));
}

/// A list or a table ends before the next line's indentation, which belongs to the next block.
#[test]
fn a_block_after_a_list_or_a_table_keeps_its_indentation() {
    for before in ["- a", "1. a", "| a |\n|---|", "[^n]: note"] {
        for target in [" p", " ## h", " | b |\n|---|"] {
            for eol in ["\n", "\r\n"] {
                let (before, target) = (before.replace('\n', eol), target.replace('\n', eol));
                let source = format!("{before}{eol}{eol}{target}{eol}");
                let mut doc = Document::parse(&source);
                assert_eq!(doc.len(), 2, "{source:?}");
                assert!(doc.insert_block(1, BlockKind::Paragraph, "new"));
                assert_eq!(doc.write(), format!("{before}{eol}{eol}new{eol}{eol}{target}{eol}"), "{source:?}");
            }
        }
    }
}

/// A paragraph may start over 4 or more columns, right after a link reference definition. Once
/// its neighbours change, keeping that indentation would turn it into a code block.
#[test]
fn a_paragraph_indented_as_far_as_code_stays_a_paragraph() {
    for indent in ["    ", "      ", "\t", "  \t"] {
        let source = format!("[a]: /u\n{indent}text\n");
        let changes: [fn(&mut Document) -> bool; 2] = [|d| d.insert_block(1, BlockKind::Paragraph, "new"), |d| d.remove_block(0)];
        for change in changes {
            let mut doc = Document::parse(&source);
            assert_eq!(doc.kind(1), Some(BlockKind::Paragraph), "{source:?}");
            assert!(change(&mut doc));
            let out = doc.write();
            let read = Document::parse(&out);
            assert_eq!(read.kind(read.len() - 1), Some(BlockKind::Paragraph), "{source:?} became {out:?}");
        }
    }
}
