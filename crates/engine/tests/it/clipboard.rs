//! US-L1-23, engine half: `block.copy` and `block.paste`.

use serde_json::{Value, json};

use crate::containers::W;

const PAGE: &str = "# Head **one**\n\nText *it* [w](https://example.org)\n\n- a\n  - b\n- [x] c\n\n1. n\n2. m\n\n> q\n>\n> - in\n\n> [!TIP]\n> tip\n\n```rust\nlet x;\n\ny\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n<details>\n<summary>t</summary>\n\nheld\n\n</details>\n\n---\n\n<div>raw</div>\n\n![i](../attachments/i.png \"c\")\n\nlast\n";

fn copy(w: &mut W, places: &[usize]) -> Value {
    let ids: Vec<String> = places.iter().map(|n| w.id(*n)).collect();
    w.ok("block.copy", json!({ "blocks": ids }))
}

/// Each block without its id and parent.
fn said(w: &mut W) -> Vec<Value> {
    let strip = |mut b: Value| {
        for key in ["block", "parent"] {
            b.as_object_mut().unwrap().remove(key);
        }
        b
    };
    w.blocks().into_iter().map(strip).collect()
}

#[test]
fn at_l1_23_a_blocks_are_copied_as_markdown_and_as_plain_text_in_page_order() {
    let mut w = W::new(PAGE);
    let before = w.body();
    // Given out of order, with a child of a block that is there too.
    let r = copy(&mut w, &[3, 1, 2]);
    assert_eq!(r["markdown"], "Text *it* [w](https://example.org)\n\n- a\n  - b");
    assert_eq!(r["text"], "Text it w\n\n- a\n  - b");
    let r = copy(&mut w, &[3]);
    assert_eq!((r["markdown"].as_str(), r["text"].as_str()), (Some("- b"), Some("- b")), "a child alone is out of its item");
    let all: Vec<usize> = (0..w.blocks().len()).collect();
    let r = copy(&mut w, &all);
    let text = r["text"].as_str().unwrap();
    for part in ["Head one\n\nText it w", "[x] c", "1. n\n2. m", "let x;\n\ny", "a\tb\n1\t2", "t\n\n  held", "last"] {
        assert!(text.contains(part), "{part:?} in {text}");
    }
    assert_eq!(w.body(), before);
    assert_eq!(w.err("block.copy", json!({ "blocks": [] })).code.as_str(), "invalid_params");
    assert_eq!(w.err("block.copy", json!({ "blocks": ["01KB0A1B2C3D4E5F6G7H8J9KMP"] })).code.as_str(), "not_found");
}

#[test]
fn what_is_copied_and_pasted_is_the_same_blocks_wherever_it_goes() {
    let mut w = W::new(PAGE);
    let blocks = said(&mut w);
    let all: Vec<usize> = (0..blocks.len()).collect();
    let markdown = copy(&mut w, &all)["markdown"].clone();
    // At the end of the page, and in a quote.
    for start in ["seed\n", "> seed\n"] {
        let mut to = W::new(start);
        let after = to.id(0);
        let before = to.body();
        let r = to.ok("block.paste", json!({ "after": after, "markdown": markdown }));
        assert_eq!(said(&mut to)[1..], blocks[..], "{start}");
        assert_eq!(r["blocks"].as_array().unwrap().len(), to.blocks().iter().skip(1).filter(|b| b.get("parent").is_none()).count());
        assert!(to.body().starts_with(&before));
        to.ok("edit.undo", json!({}));
        assert_eq!(to.body(), before, "one undo step");
    }
}

#[test]
fn at_l1_23_b_html_and_text_become_blocks_and_nothing_else_changes() {
    let mut w = W::new("a\n\n*  odd   bytes\n\nz\n");
    let html = "<meta charset='utf-8'><h2>Title</h2><p>Some <b>bold</b> <a href='javascript:x'>no</a></p><ul><li>one</li><li>two</li></ul><script>bad()</script>";
    let after = w.id(0);
    w.ok("block.paste", json!({ "after": after, "html": html }));
    // Two bulleted lists side by side are one in Markdown: the new items take its mark.
    assert_eq!(w.body(), "a\n\n## Title\n\nSome **bold** no\n\n* one\n* two\n*  odd   bytes\n\nz\n");
    let last = w.blocks().len() - 1;
    let last = w.id(last);
    w.ok("block.paste", json!({ "after": last, "text": "# 1 * 2 *\r\n- x\r\n\r\n<b>" }));
    let blocks = said(&mut w);
    assert_eq!(blocks.len(), 9, "{:?}", w.body());
    assert!(blocks[7..].iter().all(|b| b["type"] == "paragraph"), "{blocks:?}");
}

#[test]
fn items_join_the_list_they_are_pasted_in_and_other_blocks_go_after_it() {
    let mut w = W::new("- a\n  - b\n- c\n");
    let b = w.id(1);
    w.ok("block.paste", json!({ "after": b, "markdown": "- x\n  - y\n- z" }));
    assert_eq!(w.body(), "- a\n  - b\n  - x\n    - y\n  - z\n- c\n");
    w.ok("edit.undo", json!({}));
    let b = w.id(1);
    w.ok("block.paste", json!({ "after": b, "markdown": "- x\n\ntext" }));
    let types: Vec<String> = said(&mut w).iter().map(|b| b["markdown"].as_str().unwrap().to_owned()).collect();
    assert_eq!(types, ["a", "b", "x", "text", "c"], "{:?}", w.body());
}

#[test]
fn a_link_copied_to_a_page_of_another_folder_still_leads_to_the_same_file() {
    let mut w = W::new("see [p](other-aaaaaaaa.md#x) ![i](../attachments/i.png) [web](https://example.org)\n\n[f](../attachments/f.pdf)\n");
    let markdown = copy(&mut w, &[0, 1])["markdown"].clone();
    let parent = w.page.clone();
    let child = w.s.run("page.create", &json!({ "title": "Child", "parent": parent, "markdown": "c" }), &notecraft_engine::Actor::app()).unwrap();
    w.s.run("block.paste", &json!({ "page": child["page"], "markdown": markdown }), &notecraft_engine::Actor::app()).unwrap();
    let text = std::fs::read_to_string(w.ws.join(child["path"].as_str().unwrap())).unwrap();
    assert!(
        text.ends_with(
            "c\n\nsee [p](../other-aaaaaaaa.md#x) ![i](../../attachments/i.png) [web](https://example.org)\n\n[f](../../attachments/f.pdf)\n"
        ),
        "{text}"
    );
}

#[test]
fn what_cannot_be_pasted_is_refused_and_writes_nothing() {
    let mut w = W::new("a\n");
    let deep = (0..40).map(|i| format!("{}- x", "  ".repeat(i))).collect::<Vec<_>>().join("\n");
    for (params, reason) in [
        (json!({}), None),
        (json!({ "markdown": "a", "text": "b" }), None),
        (json!({ "markdown": " \n\n" }), Some("empty")),
        (json!({ "html": "<!-- x --><script>y</script>" }), Some("empty")),
        (json!({ "markdown": "<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n" }), Some("conflictMarkers")),
    ] {
        let e = w.err("block.paste", params.clone());
        assert_eq!((e.code.as_str(), e.details.get("reason").and_then(Value::as_str)), ("invalid_params", reason), "{params}");
    }
    assert_eq!(w.err("block.paste", json!({ "markdown": "x", "expectedRev": "no" })).code.as_str(), "conflict");
    // Too deep to be blocks, it is kept as it is written, or refused: never cut.
    if w.run("block.paste", json!({ "markdown": deep })).is_ok() {
        assert_eq!(w.body().matches("- x").count(), 40);
    }
}

#[test]
fn a_line_break_goes_into_code_and_nowhere_else() {
    let mut w = W::new("```\nab\n```\n\nt\n");
    let (code, text) = (w.id(0), w.id(1));
    w.ok("select.set", json!({ "block": code, "from": 1, "to": 1 }));
    w.ok("text.insert", json!({ "text": "1\n2" }));
    assert_eq!(w.body(), "```\na1\n2b\n```\n\nt\n");
    w.ok("select.set", json!({ "block": text, "from": 1, "to": 1 }));
    assert_eq!(w.err("text.insert", json!({ "text": "1\n2" })).code.as_str(), "invalid_params");
}
