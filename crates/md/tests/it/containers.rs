//! US-L1-05: quotes, callouts, toggles, code and dividers in the file (file-format §4.5 and §8):
//! their round trip inside each other and inside list items, minimal rewrites and hostile input.

use notecraft_md::{
    BlockKind, CalloutKind, Code, Document, ListItem, ListKind, Wrap, read_code, read_container, render_list, write_code, write_container,
};

/// Everything a level can be.
fn wraps() -> Vec<Wrap> {
    vec![
        Wrap::Quote,
        Wrap::Callout { kind: CalloutKind::Note },
        Wrap::Callout { kind: CalloutKind::Caution },
        Wrap::Toggle { title: "A <b> & &amp; *title*".to_string() },
    ]
}

fn leaves() -> Vec<&'static str> {
    vec![
        "text",
        "two\nlines",
        "```rust\nfn main() {}\n\n```",
        "````\n```\n````",
        "---",
        "- a\n- b",
        "- a\n\n  under a\n\n  > quoted\n\n  ```\n  code\n  ```\n\n  ---\n- [x] b",
        "1. a\n\n   <details>\n   <summary>T</summary>\n\n   - in\n\n   </details>",
        "text\n\n## heading\n\n| a |\n|---|\n| 1 |",
        "",
    ]
}

/// The leaf inside `outer` around `inner`.
fn nested(outer: &Wrap, inner: &Wrap, leaf: &str) -> String {
    let inner_source = write_container(inner, leaf, None).unwrap_or_else(|e| panic!("{inner:?} {leaf:?}: {e:?}"));
    write_container(outer, &inner_source, None).unwrap_or_else(|e| panic!("{outer:?} {inner:?} {leaf:?}: {e:?}"))
}

/// The one container that `source` is, as a page block.
fn only(source: &str) -> (Wrap, String) {
    let doc = Document::parse(source);
    assert_eq!(doc.len(), 1, "{source:?} {:?}", doc.blocks());
    assert_eq!(doc.write(), source);
    let c = read_container(doc.block_text(0).unwrap()).unwrap_or_else(|| panic!("not a container: {source:?}"));
    (c.wrap, c.inner)
}

fn lf(s: &str) -> String {
    s.replace("\r\n", "\n").trim_end_matches('\n').to_string()
}

#[test]
fn at_l1_05_a_every_container_in_every_container_reads_back_in_lf_and_crlf() {
    let mut count = 0;
    for outer in wraps() {
        for inner in wraps() {
            for leaf in leaves() {
                let written = nested(&outer, &inner, leaf);
                for source in [format!("{written}\n"), written.replace('\n', "\r\n") + "\r\n", written.clone()] {
                    let (w, text) = only(&source);
                    assert_eq!(w, outer, "{source:?}");
                    let (w2, text2) = only(lf(&text).as_str());
                    assert_eq!(w2, inner, "{source:?}");
                    assert_eq!(lf(&text2), leaf, "{source:?}");
                    // Written over itself, nothing changes.
                    let doc = Document::parse(&source);
                    let own = doc.block_text(0).unwrap();
                    let again = write_container(&outer, &text, Some(own)).unwrap();
                    assert_eq!(again, own.trim_end_matches(['\r', '\n']), "{source:?}");
                    count += 1;
                }
            }
        }
    }
    assert_eq!(count, 4 * 4 * leaves().len() * 3);
}

#[test]
fn a_changed_child_changes_only_its_own_line() {
    for outer in wraps() {
        for inner in wraps() {
            for eol in ["\n", "\r\n"] {
                let written = nested(&outer, &inner, "one\n\ntwo\n\nthree").replace('\n', eol);
                let (_, level1) = only(&written);
                let (_, level2) = only(level1.trim_end_matches(['\r', '\n']));
                let new2 = level2.replace("two", "TWO");
                let level1 = level1.trim_end_matches(['\r', '\n']);
                let new1 = write_container(&inner, &new2, Some(level1)).unwrap();
                let new0 = write_container(&outer, &new1, Some(&written)).unwrap();
                assert_eq!(new0, written.replace("two", "TWO"), "{outer:?} {inner:?} {eol:?}");
            }
        }
    }
}

#[test]
fn hand_written_marks_are_kept_when_another_line_changes() {
    // `>` without a space, a blank line of the quote written `> `, a marker in lower case.
    let old = ">[!note]\n>one\n> \n>   two";
    let c = read_container(old).unwrap();
    assert_eq!(c.wrap, Wrap::Callout { kind: CalloutKind::Note });
    let new = write_container(&c.wrap, &c.inner.replace("one", "1"), Some(old)).unwrap();
    assert_eq!(new, ">[!note]\n>1\n> \n>   two");
    let warned = write_container(&Wrap::Callout { kind: CalloutKind::Warning }, &c.inner, Some(old)).unwrap();
    assert_eq!(warned, "> [!WARNING]\n>one\n> \n>   two");
    // A toggle whose title is unchanged keeps its spelling.
    let toggle = "<details>\n<summary>a > b & c</summary>\n\nx\n\n</details>";
    let c = read_container(toggle).unwrap();
    assert_eq!(c.wrap, Wrap::Toggle { title: "a > b & c".to_string() });
    let new = write_container(&c.wrap, "y\n", Some(toggle)).unwrap();
    assert_eq!(new, "<details>\n<summary>a > b & c</summary>\n\ny\n\n</details>");
}

#[test]
fn what_the_model_cannot_hold_is_not_a_container() {
    for source in [
        "> a\nlazy",
        ">\ta",
        "> \tcode",
        "> a\rb",
        "<details open>\n<summary>T</summary>\n\nx\n\n</details>",
        "<details data-heading=\"2\">\n<summary>T</summary>\n\nx\n\n</details>",
        "<details>\n<summary>T</summary> more\n\nx\n\n</details>",
        "<details>\n<summary><b>T</b></summary>\n\nx\n\n</details>",
        "<details>\n<summary>&copy;</summary>\n\nx\n\n</details>",
        "<details><summary>T</summary>\n\nx\n\n</details>",
        "<details>\n<summary>T</summary>\nx\n</details>",
        "<details>\n<summary>T</summary>\n\nx",
    ] {
        assert_eq!(read_container(source), None, "{source:?}");
    }
    // An unknown kind, or text after the mark, is a plain quote whose text is kept.
    for source in ["> [!FOO]\n> x", "> [!NOTE] hello\n> x"] {
        let c = read_container(source).unwrap();
        assert_eq!((c.wrap, c.inner.as_str()), (Wrap::Quote, source.replace("> ", "").as_str()));
    }
}

#[test]
fn text_that_looks_like_a_callout_mark_stays_text_in_a_quote() {
    for first in ["[!NOTE]", "[!tip] 💡", "\\[!NOTE]", "\\\\[!WARNING]"] {
        let written = write_container(&Wrap::Quote, &format!("{first}\nbody"), None).unwrap();
        let c = read_container(&written).unwrap();
        assert_eq!((c.wrap, c.inner.as_str()), (Wrap::Quote, format!("{first}\nbody").as_str()), "{written:?}");
    }
}

#[test]
fn a_toggle_is_one_block_with_the_toggles_it_holds_and_others_stay_in_pieces() {
    let two = "<details>\n<summary>a</summary>\n\n<details>\n<summary>b</summary>\n\n</details>\n\n</details>\n\nafter\n";
    let doc = Document::parse(two);
    assert_eq!(doc.blocks().iter().map(|b| b.kind).collect::<Vec<_>>(), [BlockKind::Toggle, BlockKind::Paragraph]);
    // A closing tag in code closes nothing.
    let code = "<details>\n<summary>a</summary>\n\n```\n</details>\n```\n\n</details>\n";
    assert_eq!(Document::parse(code).len(), 1);
    // An open `<details>` takes the closer, so the outer one is not joined around it.
    let odd = "<details>\n<summary>a</summary>\n\n<details open>\n\nx\n\n</details>\n";
    assert!(Document::parse(odd).len() > 1);
    let unclosed = "<details>\n<summary>a</summary>\n\nx\n";
    assert_eq!(Document::parse(unclosed).len(), 2);
    for source in [two, code, odd, unclosed] {
        assert_eq!(Document::parse(source).write(), source);
    }
}

#[test]
fn code_keeps_its_text_and_its_fence_grows_when_it_must() {
    let c = read_code("~~~~ rust title\n  a\n\n~~~~").unwrap();
    assert_eq!(c, Code { language: "rust title".to_string(), code: "  a\n".to_string() });
    assert_eq!(read_code("    indented\n\n    more").unwrap().code, "indented\n\nmore");
    assert_eq!(read_code("```\nopen"), None);
    assert_eq!(read_code("\tx"), None);
    let code = |language: &str, code: &str| Code { language: language.to_string(), code: code.to_string() };
    for text in ["", "a", "\n", "a\n", "\nb", "  x  ", "```", "~~~\n``````\n", "> q\n- l\n# h\n<details>\n---"] {
        for language in ["", "rust", "a b", "c`d", "nothing-known"] {
            let want = code(language, text);
            let written = write_code(&want, None).unwrap();
            let doc = Document::parse(&format!("{written}\n"));
            assert_eq!((doc.len(), doc.kind(0)), (1, Some(BlockKind::Code)), "{written:?}");
            let got = read_code(&written).unwrap();
            // Lines of one empty line and none read alike.
            assert_eq!((got.language.as_str(), got.code.as_str()), (language, if text == "\n" { "\n" } else { text }), "{written:?}");
            assert_eq!(write_code(&got, Some(&written)).unwrap(), written);
        }
    }
    // The language alone changes the opening line alone; CRLF stays.
    let old = "  ```js\r\n  a\r\n b\r\n  ```";
    let mut c = read_code(old).unwrap();
    c.language = "rust".to_string();
    assert_eq!(write_code(&c, Some(old)).unwrap(), "  ```rust\r\n  a\r\n b\r\n  ```");
}

fn item(depth: u8, kind: ListKind, text: &str) -> ListItem {
    ListItem { depth, kind, text: text.to_string() }
}

#[test]
fn list_items_hold_blocks_that_are_read_and_written() {
    let list = [
        item(0, ListKind::Numbered, "a"),
        item(1, ListKind::Block, "under a"),
        item(1, ListKind::Block, "> quoted\n> more"),
        item(1, ListKind::Block, "| t | u |\n| --- | --- |\n| v |  |"),
        item(1, ListKind::Bulleted, "sub"),
        item(2, ListKind::Block, "```\ncode\n```"),
        item(1, ListKind::Block, "after sub"),
        item(0, ListKind::Numbered, "b"),
        item(1, ListKind::Block, "---"),
        item(1, ListKind::Block, "<details>\n<summary>T</summary>\n\n- x\n\n</details>"),
    ];
    let written = render_list(&list).unwrap();
    for source in [format!("{written}\n"), written.replace('\n', "\r\n") + "\r\n"] {
        let doc = Document::parse(&source);
        assert_eq!(doc.len(), 1, "{source:?}");
        assert_eq!(doc.list_items(0).as_deref(), Some(&list[..]), "{source:?}");
    }
    assert!(written.starts_with("1. a\n\n   under a\n\n   > quoted"), "{written}");
    assert!(written.contains("\n2. b\n"), "numbers run on past child blocks: {written}");
    // What the model does not keep leaves the whole list raw.
    for raw in ["- a\n\n  # h", "- > q", "- a\n\n  <!-- c -->", "- a\n\n  > q\nlazy"] {
        assert_eq!(Document::parse(raw).list_items(0), None, "{raw:?}");
    }
}

#[test]
fn hostile_depth_and_size_stay_quick() {
    let start = std::time::Instant::now();
    let n = 20_000;
    let inputs = [
        "> ".repeat(n) + "x\n",
        "<details>\n<summary>a</summary>\n\n".repeat(n) + &"</details>\n\n".repeat(n),
        "<details>\n<summary>a</summary>\n\n".repeat(n),
        "</details>\n\n".repeat(n),
        "- a\n\n  > q\n\n".repeat(n),
        "> a\n".repeat(n * 4),
        "```\n".repeat(n),
        format!("<details>\n<summary>{}</summary>\n\n</details>\n", "&".repeat(n * 10)),
        format!("> [!NOTE] {}\n", "💡".repeat(n)),
        format!("> {}[!NOTE]\n", "\\".repeat(n * 10)),
    ];
    for source in &inputs {
        let doc = Document::parse(source);
        assert_eq!(&doc.write(), source);
        for pos in 0..doc.len().min(50) {
            let text = doc.block_text(pos).unwrap();
            let _ = (doc.list_items(pos), read_code(text));
            if let Some(c) = read_container(text) {
                let _ = write_container(&c.wrap, &c.inner, Some(text));
            }
        }
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(60), "took {:?}", start.elapsed());
}

#[test]
fn rule_lines_later_in_a_page_are_not_taken_for_a_second_front_matter() {
    // Seen with a divider inside two quotes: the parser read all that stood between as metadata.
    let quote = "> ---\n>\n> <details>\n> <summary>a</summary>\n>\n> - b\n>\n> </details>\n";
    let source = format!("---\ntitle: t\n---\n\n{quote}\n{quote}\n---\n");
    let kinds: Vec<BlockKind> = Document::parse(&source).blocks().iter().map(|b| b.kind).collect();
    assert_eq!(kinds, [BlockKind::FrontMatter, BlockKind::Quote, BlockKind::Quote, BlockKind::Divider]);
    let kinds: Vec<BlockKind> = Document::parse("a\n\n---\nb\n---\n").blocks().iter().map(|b| b.kind).collect();
    assert_eq!(kinds, [BlockKind::Paragraph, BlockKind::Divider, BlockKind::Heading]);
}

#[test]
fn a_tab_after_the_space_of_a_quote_mark_is_content() {
    let code = "> ```\n> \tx\n> ```";
    let c = read_container(code).unwrap();
    assert_eq!(c.inner.trim_end(), "```\n\tx\n```");
    assert_eq!(write_container(&c.wrap, &c.inner, Some(code)).unwrap(), code);
    // Written into a quote without a space after its marks.
    assert_eq!(write_container(&Wrap::Quote, "```\n\tx\n  y\n```\n", Some(">```\n>x\n>y\n>```")).unwrap(), ">```\n> \tx\n>   y\n>```");
    // Where the tab would be another number of columns, the quote stays as written.
    assert_eq!(read_container("> \ttext"), None);
}

#[test]
fn only_an_emoji_on_the_mark_line_makes_a_callout_and_it_opens_the_first_paragraph() {
    for source in ["> [!WARNING] Внимание\n> x", "> [!NOTE] 注意\n> x", "> [!NOTE] «»\n> x", "> [!NOTE] ©\n> x", "> [!NOTE] 🎬 x\n> y"]
    {
        let c = read_container(source).unwrap();
        assert_eq!((c.wrap, c.inner.lines().count()), (Wrap::Quote, 2), "{source:?}");
    }
    for icon in ["💡", "⚠️", "1️⃣", "👩‍🚀"] {
        for (rest, inner) in [("\n> x", format!("{icon} x")), ("", format!("{icon} ")), ("\n> - a", format!("{icon} \n\n- a"))] {
            let c = read_container(&format!("> [!NOTE] {icon}{rest}")).unwrap();
            assert_eq!(c.wrap, Wrap::Callout { kind: CalloutKind::Note }, "{icon:?}");
            assert_eq!(c.inner.trim_end_matches('\n'), inner, "{icon:?} {rest:?}");
        }
    }
}
