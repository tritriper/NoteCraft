//! US-L1-03, md half: the text model of paragraphs and headings 1 to 3, and inserting, removing
//! and replacing blocks without touching the others.

use notecraft_md::{BlockKind, Document, TextBlock, TextError, TextKind, render_text};

fn text_blocks(doc: &Document) -> Vec<Option<TextBlock>> {
    (0..doc.len()).map(|i| doc.text_block(i)).collect()
}

fn p(text: &str) -> Option<TextBlock> {
    Some(TextBlock { kind: TextKind::Paragraph, text: text.to_string() })
}

fn h(level: u8, text: &str) -> Option<TextBlock> {
    Some(TextBlock { kind: TextKind::Heading(level), text: text.to_string() })
}

#[test]
fn reads_atx_and_setext_headings_and_leaves_deeper_ones_raw() {
    let doc = Document::parse("# One\n\n## Two ##\n\n###   Three  \n\nSet\next\n===\n\nSub\n---\n\n#### Four\n\n#\n\nplain\nlines\n");
    assert_eq!(text_blocks(&doc), vec![h(1, "One"), h(2, "Two"), h(3, "Three  "), h(1, "Set ext"), h(2, "Sub"), None, h(1, ""), p("plain\nlines")]);
    assert_eq!(doc.kind(5), Some(BlockKind::Other));
}

#[test]
fn images_attachments_and_embedded_views_are_not_text_blocks() {
    let doc =
        Document::parse("![alt](../attachments/a-b.png)\n\n[f.pdf](../attachments/x-f.pdf)\n\n[Shot](s/database.md \"notecraft:view\")\n\ntext\n");
    assert_eq!(text_blocks(&doc), vec![None, None, None, p("text")]);
}

#[test]
fn an_edit_changes_only_its_own_block_and_keeps_crlf_setext_and_raw_html() {
    let src = "---\r\nid: x\r\n---\r\n\r\nTitle\r\n=====\r\n\r\n\r\nkeep   this  \r\n\r\n<div>\r\n raw\r\n</div>\r\n\r\ntail\r\n";
    let mut doc = Document::parse(src);
    let at = (0..doc.len()).find(|&i| doc.text_block(i) == p("keep   this  ")).expect("paragraph");
    assert_eq!(doc.set_text_block(at, TextKind::Paragraph, "changed\nin two lines"), Ok("changed\nin two lines".to_string()));
    let out = doc.write();
    assert_eq!(out, src.replace("keep   this  ", "changed\r\nin two lines"));
    // Only the front matter, setext heading, html and tail blocks are byte-for-byte there.
    for part in ["---\r\nid: x\r\n---\r\n", "Title\r\n=====\r\n\r\n\r\n", "<div>\r\n raw\r\n</div>\r\n\r\ntail\r\n"] {
        assert!(out.contains(part), "{part:?}");
    }
}

#[test]
fn an_unchanged_document_is_written_as_read() {
    for src in ["", "\n", "a\n\n\n\nb", "---\nid: x\n---\nbody", "\u{feff}# t\r\n"] {
        assert_eq!(Document::parse(src).write(), src);
    }
}

#[test]
fn a_changed_heading_is_written_as_atx() {
    let mut doc = Document::parse("Set\n===\n\nafter\n");
    assert_eq!(doc.set_text_block(0, TextKind::Heading(2), "Set"), Ok("Set".to_string()));
    assert_eq!(doc.write(), "## Set\n\nafter\n");
}

#[test]
fn insert_and_remove_keep_the_other_blocks_and_one_blank_line_between_neighbours() {
    let src = "---\nid: x\n---\n\nfirst\n\n\n\nsecond\n\nthird";
    let mut doc = Document::parse(src);
    assert!(!doc.insert_block(0, BlockKind::Paragraph, "x"), "not before the front matter");
    assert!(!doc.remove_block(0), "the front matter stays");
    assert_eq!(doc.insert_text_block(2, TextKind::Heading(1), "New"), Ok("New".to_string()));
    assert_eq!(doc.write(), "---\nid: x\n---\n\nfirst\n\n# New\n\nsecond\n\nthird\n");
    let mut doc = Document::parse(src);
    assert!(doc.remove_block(2));
    assert_eq!(doc.write(), "---\nid: x\n---\n\nfirst\n\nthird\n");
    let mut doc = Document::parse(src);
    assert_eq!(doc.insert_text_block(4, TextKind::Paragraph, "last"), Ok("last".to_string()));
    assert_eq!(doc.write(), format!("{src}\n\nlast\n"));
    assert!(!doc.insert_block(99, BlockKind::Paragraph, "x"));
    assert!(!doc.remove_block(99));
}

#[test]
fn inserting_into_a_crlf_file_writes_crlf() {
    let mut doc = Document::parse("a\r\n\r\nb\r\n");
    assert!(doc.insert_text_block(1, TextKind::Paragraph, "x\ny").is_ok());
    assert_eq!(doc.write(), "a\r\n\r\nx\r\ny\r\n\r\nb\r\n");
}

#[test]
fn text_that_would_read_as_another_block_is_escaped_and_refused_when_it_cannot_read_back() {
    assert_eq!(render_text(TextKind::Paragraph, "#"), Ok(("\\#".to_string(), "#".to_string())));
    assert_eq!(render_text(TextKind::Paragraph, "## "), Ok(("\\## ".to_string(), "## ".to_string())));
    assert_eq!(render_text(TextKind::Paragraph, "- item").map(|r| r.1), Ok("- item".to_string()));
    assert_eq!(render_text(TextKind::Paragraph, ""), Ok(("&nbsp;".to_string(), String::new())));
    assert_eq!(render_text(TextKind::Paragraph, "a\n\nb"), Err(TextError::BlankLine));
    assert_eq!(render_text(TextKind::Heading(2), "a\nb"), Err(TextError::LineBreak));
    assert_eq!(render_text(TextKind::Heading(4), "a"), Err(TextError::Unrepresentable));
    assert_eq!(render_text(TextKind::Heading(2), ""), Ok(("##".to_string(), String::new())));
    // A heading keeps the space typed at its end.
    assert_eq!(render_text(TextKind::Heading(1), "Hi ").map(|r| r.0), Ok("# Hi ".to_string()));
    // The escape of a last `#` is in the file only: the held text keeps the `#` as typed.
    assert_eq!(render_text(TextKind::Heading(1), "C #"), Ok(("# C \\#".to_string(), "C #".to_string())));
}

#[test]
fn every_rendered_block_reads_back_inside_a_document() {
    let hostile = [
        "",
        " ",
        "#",
        "# x",
        "  - a",
        "1. a",
        "> q",
        "```",
        "---",
        "===",
        "a\n---",
        "<div>",
        "<!--",
        "|a|b|\n|-|-|",
        "[x]: /y",
        "$$",
        "![i](a.png)",
        "\\",
        "&nbsp;",
        "\u{1f600}e\u{301}",
        "a  \nb",
        "x ",
        "\t",
        "    code",
        "\u{feff}",
        "#hash",
        "a\u{2028}b",
    ];
    for text in hostile {
        for kind in [TextKind::Paragraph, TextKind::Heading(1), TextKind::Heading(3)] {
            let mut doc = Document::parse("keep\n\nold\n\nkeep two\n");
            match doc.set_text_block(1, kind, text) {
                Ok(held) => {
                    let out = doc.write();
                    let back = Document::parse(&out);
                    assert_eq!(back.len(), 3, "{text:?} as {kind:?}: {out:?}");
                    assert_eq!(back.text_block(1), Some(TextBlock { kind, text: held }), "{text:?} as {kind:?}: {out:?}");
                    assert_eq!(back.text_block(0), p("keep"));
                    assert_eq!(back.text_block(2), p("keep two"));
                }
                Err(_) => assert_eq!(doc.write(), "keep\n\nold\n\nkeep two\n", "a refused edit changes nothing"),
            }
        }
    }
}

fn kept(base: &Document, out: &str, except: Option<usize>) -> Result<(), usize> {
    for j in (0..base.len()).filter(|&j| Some(j) != except) {
        let t = base.block_text(j).unwrap_or("").trim_end_matches(['\r', '\n']);
        if !out.contains(t) {
            return Err(j);
        }
    }
    Ok(())
}

/// The hostile-input sweep: every corpus file (every line ending, odd blocks, cut files), every
/// edit at every position. Nothing panics, the blocks that were not touched keep their bytes, and
/// what a text edit wrote reads back as a text block.
#[test]
fn sweep_edits_at_every_position_of_every_corpus_file() {
    for (n, src) in crate::corpus().iter().enumerate() {
        let base = Document::parse(src);
        for pos in 0..=base.len() {
            let mut ins = base.clone();
            if ins.insert_text_block(pos, TextKind::Heading(2), "new").is_ok() {
                assert_eq!(kept(&base, &ins.write(), None), Ok(()), "file {n}: insert at {pos}");
            }
            let mut del = base.clone();
            if del.remove_block(pos) {
                assert_eq!(kept(&base, &del.write(), Some(pos)), Ok(()), "file {n}: remove {pos}");
            }
            for kind in [TextKind::Paragraph, TextKind::Heading(1)] {
                let mut set = base.clone();
                if set.text_block(pos).is_some() && set.set_text_block(pos, kind, "x y").is_ok() {
                    let out = set.write();
                    assert_eq!(kept(&base, &out, Some(pos)), Ok(()), "file {n}: set {pos}");
                    assert!(out.contains("x y"), "file {n}: set {pos}");
                }
            }
        }
    }
}

#[test]
fn paragraph_lines_that_would_start_a_block_get_commonmark_escapes_and_read_back_as_typed() {
    for (text, written) in [
        ("a\n- b", "a\n\\- b"),
        ("a\n# b", "a\n\\# b"),
        ("a\n1. b", "a\n1\\. b"),
        ("a\n> b", "a\n\\> b"),
        ("a\n===", "a\n\\==="),
        ("12) x", "12\\) x"),
        (" x", "&#32;x"),
        ("a\n x", "a\n&#32;x"),
        ("a 1. b", "a 1. b"),
    ] {
        let (source, held) = render_text(TextKind::Paragraph, text).unwrap();
        assert_eq!((source.as_str(), held.as_str()), (written, text));
        let doc = Document::parse(&format!("{source}\n"));
        assert_eq!(doc.len(), 1, "{text:?}");
        assert_eq!(doc.text_block(0), Some(TextBlock { kind: TextKind::Paragraph, text: text.to_string() }));
    }
}

#[test]
fn text_that_looks_like_a_written_form_is_escaped_in_turn_and_reads_back() {
    // file-format §4.5: `&nbsp;` alone, a leading `&#32;`, `\# x` and the like.
    for (text, written) in [
        ("&nbsp;", "\\&nbsp;"),
        ("&#32;x", "\\&#32;x"),
        ("&#9;x", "\\&#9;x"),
        ("\\# x", "\\\\# x"),
        ("\\- x", "\\\\- x"),
        ("1\\. x", "1\\\\. x"),
        ("a\n\\# x", "a\n\\\\# x"),
    ] {
        let (source, held) = render_text(TextKind::Paragraph, text).unwrap();
        assert_eq!((source.as_str(), held.as_str()), (written, text));
        let doc = Document::parse(&format!("{source}\n"));
        assert_eq!(doc.len(), 1, "{text:?}");
        assert_eq!(doc.text_block(0), Some(TextBlock { kind: TextKind::Paragraph, text: text.to_string() }));
    }
    assert_eq!(render_text(TextKind::Paragraph, "a\r\nb"), Err(TextError::Unrepresentable));
    let (source, held) = render_text(TextKind::Heading(1), "&#32;x").unwrap();
    assert_eq!(source, "# \\&#32;x");
    assert_eq!(Document::parse(&format!("{source}\n")).text_block(0), Some(TextBlock { kind: TextKind::Heading(1), text: held }));
}

#[test]
fn a_long_run_of_backslashes_does_not_overflow_the_stack_on_either_side() {
    // Writing: up to 1 MiB of text; reading: a file of any size.
    let text = format!("{}# x", "\\".repeat(400_000));
    let (source, held) = render_text(TextKind::Paragraph, &text).unwrap();
    assert_eq!(Document::parse(&format!("{source}\n")).text_block(0), p(&held));
    let src = format!("{}# x\n", "\\".repeat(1_000_000));
    let doc = Document::parse(&src);
    let _ = doc.text_block(0);
}

#[test]
fn text_written_like_an_escaped_form_with_more_backslashes_round_trips() {
    for (text, written) in [("\\&nbsp;", "\\\\&nbsp;"), ("\\\\&nbsp;", "\\\\\\&nbsp;")] {
        let (source, held) = render_text(TextKind::Paragraph, text).unwrap();
        assert_eq!((source.as_str(), held.as_str()), (written, text));
        assert_eq!(Document::parse(&format!("{source}\n")).text_block(0), p(text));
    }
    for text in ["\\&#32;x", "\\&#9;x", "\\&#32;", "\\\\&#32;x"] {
        let (source, held) = render_text(TextKind::Heading(2), text).unwrap();
        assert_eq!(Document::parse(&format!("{source}\n")).text_block(0), h(2, &held), "{text:?}");
        assert_eq!(held, text);
    }
}

#[test]
fn a_heading_ending_in_a_hash_then_spaces_round_trips() {
    for text in ["x # ", "# ", "x #\t", "x ## "] {
        let (source, held) = render_text(TextKind::Heading(1), text).unwrap();
        assert_eq!(Document::parse(&format!("{source}\n")).text_block(0), h(1, &held), "{text:?}");
    }
}

/// Every text `render_text` accepts reads back as the text it reports; only a carriage return is refused.
#[test]
fn generated_texts_that_are_accepted_read_back_the_same() {
    const PIECES: [&str; 16] = ["\\", "\\\\", "#", "&nbsp;", "&#32;", "&#9;", "1.", "1)", "-", ">", " ", " ", "\n", "a", "\t", "="];
    let mut seed: u64 = 0x5eed_1234_abcd_ef01;
    let mut next = move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for _ in 0..4000 {
        let n = next() % 7;
        let text: String = (0..n).map(|_| PIECES[next() % PIECES.len()]).collect();
        for kind in [TextKind::Paragraph, TextKind::Heading(1), TextKind::Heading(3)] {
            match render_text(kind, &text) {
                Ok((source, held)) => {
                    let doc = Document::parse(&format!("{source}\n"));
                    assert_eq!(doc.len(), 1, "{text:?} as {kind:?}: {source:?}");
                    assert_eq!(doc.text_block(0), Some(TextBlock { kind, text: held }), "{text:?} as {kind:?}: {source:?}");
                }
                Err(e) => {
                    let allowed = matches!(e, TextError::LineBreak | TextError::BlankLine) || text.contains('\r');
                    assert!(allowed, "{text:?} as {kind:?} refused: {e:?}");
                }
            }
        }
    }
}

/// A heading's last `#` would read as a closing mark, so the file escapes it; the text never holds
/// the escape, also for text that itself looks like the escape.
#[test]
fn a_heading_text_ending_in_a_hash_round_trips_and_the_escape_stays_in_the_file() {
    for text in ["#", "C #", "a ##", "C \\#", "C \\\\#", "\\#", "C#", "a\\#", " #", "x # "] {
        for level in 1..=3 {
            let (source, held) = render_text(TextKind::Heading(level), text).unwrap();
            assert_eq!(held, text, "{source:?}");
            assert_eq!(Document::parse(&format!("{source}\n")).text_block(0), h(level, text), "{source:?}");
        }
    }
    assert_eq!(Document::parse("# C \\#\n").text_block(0), h(1, "C #"));
}
