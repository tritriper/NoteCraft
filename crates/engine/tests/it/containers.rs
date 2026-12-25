//! Acceptance tests of US-L1-05, engine half: quotes, callouts, code, dividers and toggles through
//! `page.get`, `block.*`, `select.set` and `text.*` (AT-L1-05-a to -e). Every check reads the file
//! back.

use std::path::PathBuf;

use notecraft_engine::{Actor, CmdError, Session};
use serde_json::{Value, json};

use crate::support::*;

pub(crate) struct W {
    _dir: TempDir,
    pub(crate) ws: PathBuf,
    pub(crate) s: Session,
    pub(crate) page: String,
    path: String,
    head: String,
}

impl W {
    /// A workspace with one page whose body is exactly `body`.
    pub(crate) fn new(body: &str) -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        let r = s.run("page.create", &json!({ "title": "T", "markdown": "seed" }), &Actor::app()).unwrap();
        let (page, path) = (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string());
        let text = std::fs::read_to_string(ws.join(&path)).unwrap();
        let mut head = text.split("seed").next().unwrap().to_string();
        // A CRLF page is CRLF throughout: only then is it written so.
        if body.contains("\r\n") {
            head = head.replace('\n', "\r\n");
        }
        std::fs::write(ws.join(&path), format!("{head}{body}")).unwrap();
        W { _dir: dir, ws, s, page, path, head }
    }

    pub(crate) fn run(&mut self, id: &str, mut params: Value) -> Result<Value, CmdError> {
        if id.starts_with("block.") || id == "select.set" || id == "page.get" {
            params["page"] = json!(self.page);
        }
        self.s.run(id, &params, &Actor::app())
    }

    pub(crate) fn ok(&mut self, id: &str, params: Value) -> Value {
        self.run(id, params.clone()).unwrap_or_else(|e| panic!("{id} {params} failed: {e} on {:?}", self.body()))
    }

    pub(crate) fn err(&mut self, id: &str, params: Value) -> CmdError {
        let before = self.body();
        let e = self.run(id, params).expect_err("the command should fail");
        assert_eq!(self.body(), before, "a refused command writes nothing");
        e
    }

    pub(crate) fn body(&self) -> String {
        let text = std::fs::read_to_string(self.ws.join(&self.path)).unwrap();
        text.strip_prefix(&self.head).unwrap_or_else(|| panic!("front matter changed: {text:?}")).to_string()
    }

    pub(crate) fn blocks(&mut self) -> Vec<Value> {
        self.ok("page.get", json!({ "format": "blocks" }))["blocks"].as_array().unwrap().clone()
    }

    pub(crate) fn id(&mut self, n: usize) -> String {
        self.blocks()[n]["block"].as_str().unwrap().to_string()
    }

    /// The blocks as `type:depth:text`, the depth read from the `parent` links.
    pub(crate) fn shape(&mut self) -> Vec<String> {
        let blocks = self.blocks();
        let mut depth: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        blocks
            .iter()
            .map(|b| {
                let d = b["parent"].as_str().map_or(0, |p| depth[p] + 1);
                depth.insert(b["block"].as_str().unwrap().to_string(), d);
                format!("{}:{d}:{}", b["type"].as_str().unwrap(), b["markdown"].as_str().unwrap_or(""))
            })
            .collect()
    }

    /// The blocks without their session ids.
    fn model(&mut self) -> Vec<Value> {
        let shapes = self.shape();
        self.blocks()
            .into_iter()
            .zip(shapes)
            .map(|(mut b, shape)| {
                let o = b.as_object_mut().unwrap();
                o.remove("block");
                o.remove("parent");
                o.insert("shape".to_string(), json!(shape));
                b
            })
            .collect()
    }

    fn caret(&mut self, n: usize, at: usize) {
        let block = self.id(n);
        self.ok("select.set", json!({ "block": block, "from": at, "to": at }));
    }

    fn enter(&mut self) {
        self.ok("text.splitBlock", json!({}));
    }

    fn backspace(&mut self) {
        self.ok("text.delete", json!({ "direction": "backward" }));
    }

    fn typed(&mut self, text: &str) {
        for c in text.chars() {
            self.ok("text.insert", json!({ "text": c.to_string() }));
        }
    }

    fn undo(&mut self) {
        self.ok("edit.undo", json!({}));
    }

    fn reopen(&mut self) {
        let project = self.ws.parent().unwrap().to_path_buf();
        self.s = Session::new(registry());
        self.s.run("workspace.open", &path_param(&project), &Actor::app()).unwrap();
    }

    fn insert(&mut self, params: Value) -> String {
        self.ok("block.insert", params)["block"].as_str().unwrap().to_string()
    }
}

/// The five types, with content and properties.
fn five() -> [Value; 5] {
    [
        json!({ "type": "quote", "markdown": "a **quoted** line" }),
        json!({ "type": "callout", "markdown": "careful", "props": { "kind": "warning", "icon": "🔥" } }),
        json!({ "type": "code", "markdown": "fn a() {\n\n    b();\n}", "props": { "language": "rust" } }),
        json!({ "type": "divider" }),
        json!({ "type": "toggle", "markdown": "More & <more>" }),
    ]
}

#[test]
fn at_l1_05_a_each_type_with_content_and_children_is_identical_after_reopening() {
    for eol in ["\n", "\r\n"] {
        let mut w = W::new(&format!("intro{eol}"));
        for params in five() {
            let id = w.insert(params.clone());
            if ["quote", "callout", "toggle"].contains(&params["type"].as_str().unwrap()) {
                w.insert(json!({ "type": "paragraph", "parent": id, "markdown": "under it" }));
                for child in five() {
                    let mut child = child;
                    child["parent"] = json!(id);
                    let inner = w.insert(child.clone());
                    if ["quote", "callout", "toggle"].contains(&child["type"].as_str().unwrap()) {
                        w.insert(json!({ "type": "todo", "parent": inner, "markdown": "deep", "props": { "checked": true } }));
                    }
                }
            }
        }
        let item = w.insert(json!({ "type": "bulleted", "markdown": "item" }));
        for child in five() {
            let mut child = child;
            child["parent"] = json!(item);
            w.insert(child);
        }
        let before = w.model();
        assert_eq!(before.len(), 1 + 3 * 10 + 2 + 6, "{before:#?}");
        let body = w.body();
        assert_eq!(body.contains("\r\n"), eol == "\r\n", "{body:?}");
        assert!(!body.replace("\r\n", "\n").contains('\r'));
        w.reopen();
        assert_eq!(w.model(), before, "{body}");
        assert_eq!(w.body(), body, "reading writes nothing");
    }
}

#[test]
fn the_written_forms_are_those_of_the_file_format() {
    let mut w = W::new("");
    for params in five() {
        w.insert(params);
    }
    assert_eq!(
        w.body(),
        "> a **quoted** line\n\n> [!WARNING]\n> 🔥 careful\n\n```rust\nfn a() {\n\n    b();\n}\n```\n\n---\n\n<details>\n<summary>More & &lt;more></summary>\n\n</details>\n"
    );
}

#[test]
fn an_edit_in_one_child_leaves_the_other_bytes_of_the_container() {
    let body = "before\n\n>[!note]\n>lead\n> \n> * one\n> * two\n>\n> ~~~py\n> x = 1\n> ~~~\n\n<details>\n<summary>a & b</summary>\n\n> > deep\n>\n> - [ ] task\n\nlast\n\n</details>\n\nafter\n";
    for eol in ["\n", "\r\n"] {
        let body = body.replace('\n', eol);
        let mut w = W::new(&body);
        let shape = w.shape();
        assert_eq!(shape.len(), 11, "{shape:?}");
        for (find, block) in [("lead", 1), ("one", 2), ("two", 3), ("x = 1", 4), ("deep", 7), ("task", 8), ("last", 9), ("after", 10)] {
            let id = w.id(block);
            let new = find.to_uppercase();
            w.ok("block.setText", json!({ "block": id, "markdown": new }));
            assert_eq!(w.body(), body.replacen(find, &new, 1), "{find} {eol:?}");
            w.undo();
        }
        let task = w.id(8);
        w.ok("block.setChecked", json!({ "block": task, "checked": true }));
        assert_eq!(w.body(), body.replace("[ ]", "[x]"));
    }
}

#[test]
fn at_l1_05_b_choosing_a_language_writes_the_info_string() {
    let mut w = W::new("  ~~~\n  x\n  ~~~\n\ntail");
    let code = w.id(0);
    w.ok("block.setProps", json!({ "block": code, "props": { "language": "python" } }));
    assert_eq!(w.body(), "  ~~~python\n  x\n  ~~~\n\ntail\n");
    assert_eq!(w.blocks()[0]["language"], "python");
    // An unknown language is kept as written.
    w.ok("block.setProps", json!({ "block": code, "props": { "language": "klingon v2" } }));
    assert_eq!(w.blocks()[0]["language"], "klingon v2");
    w.ok("block.setProps", json!({ "block": code, "props": { "language": "" } }));
    assert_eq!(w.body(), "  ~~~\n  x\n  ~~~\n\ntail\n");
    for props in [json!({ "language": "a`b" }), json!({ "kind": "tip" }), json!({ "level": 2 })] {
        assert_eq!(w.err("block.setProps", json!({ "block": code, "props": props })).code.as_str(), "invalid_params");
    }
    let tail = w.id(1);
    assert_eq!(w.err("block.setProps", json!({ "block": tail, "props": { "language": "c" } })).code.as_str(), "invalid_params");
}

#[test]
fn at_l1_05_c_changing_a_callout_kind_changes_the_marker() {
    let mut w = W::new("> [!note]\n> a\n> \n>b\n\nx\n");
    let callout = w.id(0);
    for (kind, marker) in [("tip", "TIP"), ("important", "IMPORTANT"), ("warning", "WARNING"), ("caution", "CAUTION"), ("note", "NOTE")] {
        w.ok("block.setProps", json!({ "block": callout, "props": { "kind": kind } }));
        assert_eq!(w.body(), format!("> [!{marker}]\n> a\n> \n>b\n\nx\n"));
        assert_eq!(w.blocks()[0]["kind"], kind);
    }
    for props in [json!({ "kind": "danger" }), json!({ "icon": "ab" }), json!({ "icon": "🎬🎬" }), json!({ "language": "c" })] {
        assert_eq!(w.err("block.setProps", json!({ "block": callout, "props": props })).code.as_str(), "invalid_params");
    }
}

#[test]
fn at_l1_05_e_a_paragraph_after_an_item_quote_callout_or_toggle_nests_under_it_and_survives_a_reload() {
    let holders = ["- item", "1. item", "- [ ] item", "> quote", "> [!TIP]\n> tip", "<details>\n<summary>t</summary>\n\n</details>", "- a\n  - b"];
    for holder in holders {
        for eol in ["\n", "\r\n"] {
            let body = format!("{holder}\n\nchild\n\nrest\n").replace('\n', eol);
            let mut w = W::new(&body);
            let n = w.blocks().len() - 2;
            let child = w.id(n);
            w.ok("block.indent", json!({ "block": child }));
            w.reopen();
            let blocks = w.blocks();
            assert_eq!(blocks[n]["markdown"], "child", "{holder} {blocks:?}");
            let under = if holder == "- a\n  - b" { 0 } else { n - 1 };
            assert_eq!(blocks[n]["parent"], blocks[under]["block"], "{holder}: {:?}", w.body());
            assert_eq!(blocks[n + 1]["parent"], Value::Null, "{holder}");
            assert!(w.body().starts_with(&holder.replace('\n', eol)[..6]), "{:?}", w.body());
            assert!(!w.body().replace("\r\n", "\n").contains('\r'));
            // And out again.
            let child = w.id(n);
            w.ok("block.outdent", json!({ "block": child }));
            assert_eq!(w.blocks()[n]["parent"], Value::Null, "{holder}");
        }
    }
    // After a paragraph, a heading, code or a divider there is nothing to nest under.
    for before in ["para", "# h", "```\nc\n```", "---"] {
        let mut w = W::new(&format!("{before}\n\nchild\n"));
        let child = w.id(1);
        assert_eq!(w.err("block.indent", json!({ "block": child })).code.as_str(), "disabled", "{before}");
        assert_eq!(w.err("block.outdent", json!({ "block": child })).code.as_str(), "disabled");
    }
}

#[test]
fn outdent_takes_a_block_out_after_its_container_and_keeps_the_rest_inside() {
    let mut w = W::new("> q\n>\n> a\n>\n> b\n");
    let a = w.id(1);
    w.ok("block.outdent", json!({ "block": a }));
    assert_eq!(w.shape(), ["quote:0:q", "paragraph:1:b", "paragraph:0:a"]);
}

#[test]
fn the_marks_typed_at_the_start_make_blocks_and_undo_gives_the_characters_back() {
    let mut w = W::new("x\n\nkeep\n");
    w.caret(0, 0);
    w.typed("> ");
    assert_eq!(w.shape(), ["quote:0:x", "paragraph:0:keep"]);
    assert_eq!(w.body(), "> x\n\nkeep\n");
    w.undo();
    assert_eq!(w.shape(), ["paragraph:0:> x", "paragraph:0:keep"]);

    for (mark, shape, written) in [
        ("```", vec!["code:0:", "paragraph:0:keep"], "```\n```\n\nkeep\n"),
        ("```rust", vec!["code:0:", "paragraph:0:keep"], "```rust\n```\n\nkeep\n"),
        ("---", vec!["divider:0:", "paragraph:0:", "paragraph:0:keep"], "---\n\n&nbsp;\n\nkeep\n"),
    ] {
        let mut w = W::new("&nbsp;\n\nkeep\n");
        w.caret(0, 0);
        w.typed(mark);
        let typed = w.body();
        w.enter();
        assert_eq!(w.shape(), shape, "{mark}");
        assert_eq!(w.body(), written, "{mark}");
        // The caret is in the new block.
        w.typed("z");
        assert!(w.body().contains('z'), "{mark}");
        w.undo();
        w.undo();
        assert_eq!(w.body(), typed, "{mark}");
    }
    // Only at the end of a paragraph that is nothing but the mark.
    let mut w = W::new("a --- b\n\n---x\n");
    w.caret(1, 4);
    w.enter();
    assert_eq!(w.shape()[1], "paragraph:0:---x");
}

#[test]
fn enter_in_code_breaks_the_line_and_in_a_quote_or_toggle_title_makes_a_paragraph_after() {
    let mut w = W::new("```\nab\n```\n");
    w.caret(0, 1);
    w.enter();
    w.enter();
    assert_eq!(w.body(), "```\na\n\nb\n```\n");
    w.backspace();
    w.backspace();
    assert_eq!(w.body(), "```\nab\n```\n");

    for (body, written) in [
        ("> ab\n>\n> - c\n", "> a\n>\n> - c\n\nb\n"),
        ("> [!TIP]\n> ab\n", "> [!TIP]\n> a\n\nb\n"),
        ("<details>\n<summary>ab</summary>\n\nc\n\n</details>\n", "<details>\n<summary>a</summary>\n\nc\n\n</details>\n\nb\n"),
    ] {
        let mut w = W::new(body);
        w.caret(0, 1);
        w.enter();
        assert_eq!(w.body(), written);
        w.typed("!");
        assert_eq!(w.body(), written.replace("\n\nb\n", "\n\n!b\n"));
    }
    // Inside a container Enter splits into two paragraphs there.
    let mut w = W::new("> q\n>\n> ab\n");
    w.caret(1, 1);
    w.enter();
    assert_eq!(w.shape(), ["quote:0:q", "paragraph:1:a", "paragraph:1:b"]);
}

#[test]
fn backspace_at_the_start_makes_a_paragraph_and_children_move_out() {
    for (body, shape) in [
        ("> a\n>\n> b\n", vec!["paragraph:0:a", "paragraph:0:b"]),
        ("> [!NOTE]\n> a\n", vec!["paragraph:0:a"]),
        ("<details>\n<summary>a</summary>\n\n- b\n\n</details>\n", vec!["paragraph:0:a", "bulleted:0:b"]),
        ("```\na **b**\n  # c\n\nd\n```\n", vec!["paragraph:0:a \\*\\*b\\*\\*\\\n  # c", "paragraph:0:d"]),
    ] {
        let mut w = W::new(body);
        w.caret(0, 0);
        w.backspace();
        assert_eq!(w.shape(), shape, "{body:?} {:?}", w.body());
    }
    // A paragraph merges into the text before it, never into code, and takes a divider away.
    let mut w = W::new("> a\n>\n> b\n");
    w.caret(1, 0);
    w.backspace();
    assert_eq!(w.body(), "> ab\n");
    let mut w = W::new("```\nc\n```\n\n**p**\n");
    w.caret(1, 0);
    w.backspace();
    assert_eq!(w.body(), "```\nc\n```\n\n**p**\n");
    w.typed("!");
    assert_eq!(w.body(), "```\nc!\n```\n\n**p**\n");
    let mut w = W::new("a\n\n---\n\nb\n");
    w.caret(2, 0);
    w.backspace();
    assert_eq!(w.body(), "a\n\nb\n");
    let mut w = W::new("a\n\n---\n\nb\n");
    w.caret(0, 1);
    w.ok("text.delete", json!({ "direction": "forward" }));
    assert_eq!(w.body(), "a\n\nb\n");
}

#[test]
fn turn_into_goes_between_the_types_and_keeps_the_text() {
    let types = ["paragraph", "bulleted", "todo", "quote", "callout", "toggle", "code", "heading"];
    for from in types {
        for to in types {
            let mut w = W::new("intro\n\nend\n");
            let mut params = json!({ "type": from, "markdown": "some words", "after": w.id(0) });
            if from == "heading" {
                params["props"] = json!({ "level": 2 });
            }
            let block = w.insert(params);
            let mut turn = json!({ "block": block, "type": to });
            if to == "heading" {
                turn["level"] = json!(3);
            }
            w.ok("block.turnInto", turn);
            assert_eq!(w.shape()[1], format!("{to}:0:some words"), "{from} to {to}: {:?}", w.body());
            assert_eq!(w.shape().len(), 3, "{from} to {to}: {:?}", w.body());
        }
    }
    // Children move out after a type that has none, and stay in one that has.
    let mut w = W::new("> a\n>\n> b\n\nend\n");
    let quote = w.id(0);
    w.ok("block.turnInto", json!({ "block": quote, "type": "toggle" }));
    assert_eq!(w.shape(), ["toggle:0:a", "paragraph:1:b", "paragraph:0:end"]);
    w.ok("block.turnInto", json!({ "block": quote, "type": "code" }));
    assert_eq!(w.shape(), ["code:0:a", "paragraph:0:b", "paragraph:0:end"]);
    let mut w = W::new("---\n\n| a |\n|---|\n");
    for n in 0..2 {
        let block = w.id(n);
        assert_eq!(w.err("block.turnInto", json!({ "block": block, "type": "paragraph" })).code.as_str(), "invalid_params");
    }
    let mut w = W::new("a\n");
    let a = w.id(0);
    assert_eq!(w.err("block.turnInto", json!({ "block": a, "type": "divider" })).code.as_str(), "invalid_params");
}

#[test]
fn code_has_no_marks_and_a_divider_no_text() {
    let mut w = W::new("```\nabc\n```\n\n---\n");
    let code = w.id(0);
    w.ok("select.set", json!({ "block": code, "from": 0, "to": 3 }));
    assert_eq!(w.err("text.toggleMark", json!({ "mark": "bold" })).code.as_str(), "invalid_params");
    assert_eq!(w.err("text.setLink", json!({ "url": "https://example.com" })).code.as_str(), "invalid_params");
    let divider = w.id(1);
    assert_eq!(w.err("block.setText", json!({ "block": divider, "markdown": "x" })).code.as_str(), "invalid_params");
    assert_eq!(w.err("block.insert", json!({ "type": "divider", "markdown": "x" })).code.as_str(), "invalid_params");
    w.ok("block.setText", json!({ "block": code, "markdown": "```\n~~~\n" }));
    assert_eq!(w.body(), "````\n```\n~~~\n\n````\n\n---\n");
    assert_eq!(w.blocks()[0]["markdown"], "```\n~~~\n");
}

#[test]
fn deleting_and_nesting_depth_are_bounded_and_hostile_pages_read() {
    let mut w = W::new("> a\n>\n> b\n\nc\n");
    let quote = w.id(0);
    w.ok("block.delete", json!({ "block": quote }));
    assert_eq!(w.body(), "c\n");
    let mut parent = w.insert(json!({ "type": "quote", "markdown": "q0" }));
    let mut depth = 1;
    let refused = loop {
        match w.run("block.insert", json!({ "type": "quote", "markdown": "q", "parent": parent })) {
            Ok(v) => parent = v["block"].as_str().unwrap().to_string(),
            Err(e) => break e,
        }
        depth += 1;
        assert!(depth < 40, "no depth limit");
    };
    assert_eq!((depth, refused.details.get("reason")), (31, Some(&json!("too_deep"))));
    w.reopen();
    assert_eq!(w.blocks().iter().filter(|b| b["type"] == "quote").count(), 31);
    for body in ["> ".repeat(5000) + "x\n", "<details>\n<summary>a</summary>\n\n".repeat(2000) + &"</details>\n\n".repeat(2000)] {
        let mut w = W::new(&body);
        assert!(!w.blocks().is_empty());
        assert_eq!(w.body(), body);
    }
}

/// A page with every construct against every other, each text its own word.
const RICH: &str = "head  \n\n> qa\n>\n> qb\n>\n> - qc\n>\n>   qd\n>   - qe\n>\n> ```\n> qf\n> ```\n>\n> ---\n\n> [!TIP] 💡\n> ca\n> > cb\n\n<details>\n<summary>ta</summary>\n\ntb\n\n<details>\n<summary>tc</summary>\n\n</details>\n\n1. td\n\n</details>\n\n- la\n\n  lb\n\n  > lc\n  - ld\n\n    ```\n    le\n    ```\n- lf\n\n```js\nma\n```\n\n---\n\nmb\n\n## mc\n\nmd\n\n| raw |\n|-----|\n\n    me\n\n- na\n\ntail  \n";

fn words(blocks: &[Value]) -> Vec<String> {
    let mut out: Vec<String> = blocks
        .iter()
        .flat_map(|b| b["markdown"].as_str().unwrap_or("").split(|c: char| !c.is_alphanumeric()).map(str::to_string).collect::<Vec<_>>())
        .filter(|w| !w.is_empty())
        .collect();
    out.sort();
    out
}

/// Every command on every block: it works or says why, never loses a text, and the lines it does
/// not concern keep their bytes.
#[test]
fn every_command_on_every_block_of_a_nested_page_keeps_the_texts() {
    let mut refused: Vec<String> = Vec::new();
    for (eol, final_newline) in [("\n", true), ("\r\n", true), ("\n", false), ("\r\n", false)] {
        let mut body = RICH.replace('\n', eol);
        if !final_newline {
            body.truncate(body.len() - eol.len());
        }
        let mut w = W::new(&body);
        let original = w.blocks();
        let all = words(&original);
        let mut actions: Vec<(&str, Value)> = Vec::new();
        for ty in ["paragraph", "bulleted", "numbered", "todo", "quote", "callout", "code", "toggle", "heading"] {
            let mut p = json!({ "type": ty });
            if ty == "heading" {
                p["level"] = json!(1);
            }
            actions.push(("block.turnInto", p));
        }
        actions.push(("block.indent", json!({})));
        actions.push(("block.outdent", json!({})));
        actions.push(("block.delete", json!({})));
        for (at, forward) in [("start", false), ("end", true)] {
            actions.push(("text.delete", json!({ "at": at, "direction": if forward { "forward" } else { "backward" } })));
        }
        for typed in ["x", " "] {
            actions.push(("text.insert", json!({ "at": "start", "text": typed })));
            actions.push(("text.insert", json!({ "at": "end", "text": typed })));
        }
        for at in ["start", "middle", "end"] {
            actions.push(("text.splitBlock", json!({ "at": at })));
        }
        for ty in ["paragraph", "bulleted", "quote", "divider", "code", "toggle"] {
            actions.push(("block.insert", json!({ "type": ty, "key": "after" })));
            actions.push(("block.insert", json!({ "type": ty, "key": "parent" })));
        }
        for n in 0..original.len() {
            for (command, params) in &actions {
                let mut params = params.clone();
                let block = w.id(n);
                let text = original[n]["markdown"].as_str().unwrap_or("");
                let len = text.chars().count();
                if command.starts_with("text.") {
                    let at = match params.as_object_mut().unwrap().remove("at").unwrap().as_str().unwrap() {
                        "start" => 0,
                        "middle" => len / 2,
                        _ => len,
                    };
                    if w.run("select.set", json!({ "block": block, "from": at, "to": at })).is_err() {
                        continue;
                    }
                } else if *command == "block.insert" {
                    let key = params.as_object_mut().unwrap().remove("key").unwrap();
                    params[key.as_str().unwrap()] = json!(block);
                } else {
                    params["block"] = json!(block);
                }
                let what = format!("{command} {params} on {n} {} {:?} {eol:?}", original[n]["type"], text);
                match w.run(command, params.clone()) {
                    Err(e) => {
                        assert_eq!(w.body(), body, "{what}: a refusal writes nothing");
                        let reason = e.details.get("reason").and_then(Value::as_str).unwrap_or("").to_string();
                        if reason == "unrepresentable" || e.code.as_str() == "internal" {
                            refused.push(format!("{what}: {e}"));
                        }
                    }
                    Ok(v) => {
                        if v["changed"] == false || w.body() == body {
                            continue;
                        }
                        let now = w.blocks();
                        let deleted = *command == "block.delete";
                        let mut have = words(&now);
                        // Splitting a word in two, or joining two.
                        let joined = |v: &[String]| {
                            let mut c: Vec<char> = v.concat().chars().collect();
                            c.sort_unstable();
                            c
                        };
                        if !deleted && *command != "text.insert" {
                            have.retain(|w| w != "js");
                            let mut want = all.clone();
                            want.retain(|w| w != "js");
                            assert_eq!(joined(&have), joined(&want), "{what}:\n{}", w.body());
                        }
                        let written = w.body();
                        assert!(eol == "\n" || !written.replace("\r\n", "").contains(['\r', '\n']), "{what}: {written:?}");
                        if !text.is_empty() {
                            if n > 0 {
                                assert!(written.starts_with(&format!("head  {eol}")), "{what}: {written:?}");
                            }
                            if n + 1 < original.len() && text != "na" {
                                assert!(
                                    written.ends_with(&format!("{eol}tail  {eol}")) || written.ends_with(&format!("{eol}tail  ")),
                                    "{what}: {written:?}"
                                );
                            }
                        }
                        w.undo();
                        assert_eq!(w.body(), body, "{what}: undo");
                    }
                }
            }
        }
    }
    assert!(refused.is_empty(), "{} refusals:\n{}", refused.len(), refused.join("\n"));
}

/// Text that looks like markup stays text in every kind of block: it is held as typed, or the
/// command says why it cannot be, and nothing else changes.
#[test]
fn text_that_looks_like_markup_stays_the_text_of_its_block() {
    let texts = [
        "[!NOTE]",
        "[!tip] 💡",
        "\\[!NOTE]",
        "- a",
        "* * *",
        "# a",
        "> a",
        "```",
        "~~~",
        "---",
        "===",
        "___",
        "<details>",
        "</details>",
        "</summary>",
        "<summary>x</summary>",
        "<!-- c",
        "<b>",
        "a < b & c",
        "&amp;",
        "&lt;",
        "&nbsp;",
        " lead",
        "trail ",
        "\\",
        "1. a",
        "|a|",
        "[x]: /y",
        "[ ] a",
        "`",
        "**",
        "![x](y)",
        "a  ",
        "+",
        "2)",
    ];
    let body = "> q\n>\n> p\n\n> [!TIP]\n> c\n\n<details>\n<summary>t</summary>\n\nin\n\n- li\n\n  under\n\n</details>\n\ntail\n";
    let mut wrong = Vec::new();
    let mut w = W::new(body);
    let blocks = w.blocks().len();
    for n in 0..blocks {
        for text in texts {
            let block = w.id(n);
            let before = w.model();
            match w.run("block.setText", json!({ "block": block, "markdown": text })) {
                Err(e) => {
                    assert_eq!(w.body(), body);
                    wrong.push(format!("{n} {} {text:?}: {e}", before[n]["type"]));
                }
                Ok(_) => {
                    if w.body() == body {
                        continue;
                    }
                    let mut want = before.clone();
                    want[n]["markdown"] = json!(text);
                    want[n]["shape"] = json!(format!(
                        "{}:{}:{text}",
                        want[n]["type"].as_str().unwrap(),
                        want[n]["shape"].as_str().unwrap().split(':').nth(1).unwrap()
                    ));
                    w.reopen();
                    assert_eq!(w.model(), want, "{n} {text:?}: {:?}", w.body());
                    std::fs::write(w.ws.join(&w.path), format!("{}{body}", w.head)).unwrap();
                }
            }
        }
    }
    // Only an image line has a form of its own that is not text.
    wrong.retain(|w| !w.contains("\"![x](y)\""));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Odd but valid layouts, one top-level block (or list) each, every text its own word.
const ODD: [&str; 12] = [
    "> qa\n>\n>\n> qb\n>\n",
    ">qc\n> \n>qd\n>\n",
    ">   qe\n>  \n>\n",
    "> ```\n> \tqf\n> ```\n>\n> > qg\n> >\n",
    "> [!NOTE]\n> qh\n>\n>\n> qi\n>\n",
    "<details>\n<summary>qj</summary>\n\n\nqk\n\n\n</details>\n",
    "<details>\n<summary>qz</summary>\n\n\n</details>\n",
    "~~~\nql\n\tqm\n~~~\n",
    "- qn\n\n  > qo\n  >\n- [ ] qp\n",
    "> - qq\n>\n>\n> - qr\n>\n",
    "- qs\n\n  <details>\n  <summary>qt</summary>\n\n\n  </details>\n",
    "qu\n",
];

/// Whether every line of `old` is in `new`, in order.
fn kept_lines(old: &str, new: &str) -> bool {
    let mut new = new.lines();
    old.lines().all(|l| new.any(|n| n == l))
}

/// The segment the word of block `n` (or of the first block under it that has one) stands in.
fn segment_of(blocks: &[Value], n: usize, segments: &[String]) -> usize {
    let word =
        blocks.iter().skip(n).find_map(|b| b["markdown"].as_str().filter(|t| !t.is_empty())).and_then(|t| t.split_whitespace().next()).unwrap();
    segments.iter().position(|s| s.contains(word)).unwrap()
}

/// One block of the page of odd layouts, and what to check it against.
struct At<'a> {
    w: W,
    body: &'a str,
    eol: &'a str,
    segments: &'a [String],
    blocks: Vec<Value>,
    n: usize,
    wrong: Vec<String>,
}

impl At<'_> {
    fn of(&self, name: &str) -> String {
        self.blocks[self.n][name].as_str().unwrap_or("").to_string()
    }

    fn what(&self, command: &str, p: &Value) -> String {
        format!("{command} {p} on {} {} {:?}: {:?}", self.n, self.of("type"), self.of("markdown"), self.w.body())
    }

    /// Whether nothing is under the block.
    fn leaf(&self) -> bool {
        self.blocks.get(self.n + 1).is_none_or(|next| next["parent"] != self.blocks[self.n]["block"])
    }

    fn nothing_to_change(&mut self) {
        let (n, ty, text) = (self.n, self.of("type"), self.of("markdown"));
        // Nothing to change: nothing written.
        let mut same: Vec<(&str, Value)> = vec![("block.setProps", json!({ "props": {} }))];
        if ty != "divider" {
            same.push(("block.setText", json!({ "markdown": text })));
        }
        match ty.as_str() {
            "todo" => same.push(("block.setChecked", json!({ "checked": self.blocks[n]["checked"] }))),
            "code" => same.push(("block.setProps", json!({ "props": { "language": self.blocks[n]["language"] } }))),
            "callout" => same.push(("block.setProps", json!({ "props": { "kind": self.blocks[n]["kind"], "icon": "" } }))),
            _ => {}
        }
        if ty != "divider" {
            same.push(("block.turnInto", json!({ "type": ty })));
            same.push(("text.insert", json!({ "text": "", "at": 0 })));
            same.push(("text.delete", json!({ "direction": "forward", "unit": "char", "at": usize::MAX, "probe": true })));
            same.push(("text.toggleMark", json!({ "mark": "bold", "at": 0 })));
        }
        for (command, mut params) in same {
            let o = params.as_object_mut().unwrap();
            let at = o.remove("at").and_then(|a| a.as_u64());
            let probe = o.remove("probe").is_some();
            if let Some(at) = at {
                let at = at.min(text.chars().count() as u64);
                let block = self.w.id(n);
                self.w.ok("select.set", json!({ "block": block, "from": at, "to": at }));
            } else {
                params["block"] = json!(self.w.id(n));
            }
            match self.w.run(command, params.clone()) {
                Ok(v) if v["changed"] == false || !probe => {
                    if self.w.body() != self.body {
                        self.wrong.push(self.what(command, &params));
                        std::fs::write(self.w.ws.join(&self.w.path), format!("{}{}", self.w.head, self.body)).unwrap();
                    }
                }
                Ok(_) => {
                    self.w.undo();
                }
                Err(_) => assert_eq!(self.w.body(), self.body),
            }
        }
    }

    fn text_change(&mut self) {
        let (n, text) = (self.n, self.of("markdown"));
        // A change of its text changes those bytes and no other.
        if !text.is_empty() {
            let word = text.split_whitespace().next().unwrap();
            for (command, params, new) in [
                ("block.setText", json!({ "block": self.w.id(n), "markdown": text.replacen(word, "WORD", 1) }), self.body.replacen(word, "WORD", 1)),
                ("text.insert", json!({ "text": "Z" }), self.body.replacen(word, &format!("Z{word}"), 1)),
            ] {
                if command == "text.insert" {
                    if text.starts_with(char::is_whitespace) {
                        continue;
                    }
                    let block = self.w.id(n);
                    self.w.ok("select.set", json!({ "block": block, "from": 0, "to": 0 }));
                }
                self.w.ok(command, params.clone());
                // A file without a final newline gets one when it changes (as everywhere).
                // The edited block itself is written without indentation of its own.
                let plain = new.replacen("  WORD", "WORD", 1).replacen(&format!("  Z{word}"), &format!("Z{word}"), 1);
                let got = self.w.body();
                let trim = |s: &str| s.trim_end_matches(['\r', '\n']).to_string();
                if trim(&got) != trim(&new) && trim(&got) != trim(&plain) {
                    self.wrong.push(self.what(command, &params));
                }
                self.w.undo();
                assert_eq!(self.w.body(), self.body);
            }
        }
    }

    fn structure(&mut self) {
        let (n, ty, text) = (self.n, self.of("type"), self.of("markdown"));
        let k = segment_of(&self.blocks, n, self.segments);
        // Structure.
        let mut actions: Vec<(&str, Value, Option<u64>)> = Vec::new();
        for ty in ["paragraph", "bulleted", "numbered", "todo", "quote", "callout", "code", "toggle"] {
            actions.push(("block.turnInto", json!({ "type": ty }), None));
            actions.push(("block.insert", json!({ "type": ty, "markdown": "new" }), None));
        }
        actions.push(("block.insert", json!({ "type": "divider" }), None));
        for command in ["block.indent", "block.outdent", "block.delete"] {
            actions.push((command, json!({}), None));
        }
        let len = text.chars().count() as u64;
        for at in [0, len / 2, len] {
            actions.push(("text.splitBlock", json!({}), Some(at)));
        }
        actions.push(("text.delete", json!({ "direction": "backward" }), Some(0)));
        actions.push(("text.delete", json!({ "direction": "forward" }), Some(len)));
        for (command, mut params, at) in actions {
            if at.is_some() && ty == "divider" {
                continue;
            }
            if let Some(at) = at {
                let block = self.w.id(n);
                self.w.ok("select.set", json!({ "block": block, "from": at, "to": at }));
            } else if command == "block.insert" {
                params["after"] = json!(self.w.id(n));
            } else {
                params["block"] = json!(self.w.id(n));
            }
            match self.w.run(command, params.clone()) {
                Err(e) => {
                    assert_eq!(self.w.body(), self.body, "a refusal writes nothing");
                    if e.details.get("reason") == Some(&json!("unrepresentable")) {
                        self.wrong.push(format!("{}: {e}", self.what(command, &params)));
                    }
                }
                Ok(v) => {
                    if self.w.body() == self.body {
                        continue;
                    }
                    if v["changed"] == false {
                        self.wrong.push(self.what(command, &params));
                    }
                    let new = self.w.body();
                    // Joining takes a neighbour in; nesting goes into the block before.
                    let reach = usize::from(command == "text.delete" || command == "block.indent");
                    let before = self.segments[..k.saturating_sub(reach)].join(self.eol);
                    let before = before.trim_end_matches(['\r', '\n']);
                    let after = self.segments.get(k + 1 + reach..).unwrap_or(&[]).join(self.eol);
                    let after = after.trim_end_matches(['\r', '\n']);
                    let mut ok = new.starts_with(before) && new.trim_end_matches(['\r', '\n']).ends_with(after);
                    if command == "block.insert" {
                        ok &= kept_lines(self.body, &new);
                    } else if command == "block.delete" && self.leaf() {
                        // Deleting writes nothing new but the lines that part what was apart.
                        ok &= new.lines().filter(|l| !self.body.lines().any(|b| b == *l)).all(|l| l.trim_matches(['>', ' ']).is_empty());
                    } else if self.leaf() && !text.is_empty() && command != "text.delete" {
                        // The lines that do not hold its text stay.
                        let word = text.split_whitespace().next().unwrap();
                        // Its own lines and fences, and the marks of a container it leaves, go with it.
                        let own = |l: &str| {
                            l.contains(word)
                                || text.lines().any(|t| !t.trim().is_empty() && l.contains(t.trim()))
                                || l.trim_matches(['>', ' ', '`', '~', '\r']).is_empty()
                                || (ty == "toggle" && l.trim_start().starts_with('<'))
                        };
                        let others: String = self.segments[k].lines().filter(|l| !own(l)).map(|l| format!("{l}\n")).collect();
                        ok &= kept_lines(&others, &new);
                    }
                    if !ok {
                        self.wrong.push(self.what(command, &params));
                    }
                    self.w.undo();
                    assert_eq!(self.w.body(), self.body);
                }
            }
        }
    }
}

/// Every command on every block of a page of odd layouts: every byte outside the block concerned
/// stays, and a command that changes nothing writes nothing.
#[test]
fn every_command_leaves_every_byte_outside_its_block() {
    let mut wrong: Vec<String> = Vec::new();
    for (eol, final_newline) in [("\n", true), ("\r\n", true), ("\n", false), ("\r\n", false)] {
        let segments: Vec<String> = ODD.iter().map(|s| s.replace('\n', eol)).collect();
        let mut body = segments.join(eol);
        if !final_newline {
            body.truncate(body.len() - eol.len());
        }
        let mut w = W::new(&body);
        let blocks = w.blocks();
        for n in 0..blocks.len() {
            let mut at = At { w, body: &body, eol, segments: &segments, blocks: blocks.clone(), n, wrong: std::mem::take(&mut wrong) };
            at.nothing_to_change();
            at.text_change();
            at.structure();
            (w, wrong) = (at.w, at.wrong);
        }
    }
    let shown: Vec<&String> = wrong.iter().take(25).collect();
    assert!(wrong.is_empty(), "{} wrong:\n{shown:#?}", wrong.len());
}

#[test]
fn enter_before_the_text_of_a_container_puts_an_empty_paragraph_before_it() {
    for (body, written) in [
        ("> ab\n>\n> - c\n", "&nbsp;\n\n> ab\n>\n> - c\n"),
        ("> [!TIP]\n> ab\n", "&nbsp;\n\n> [!TIP]\n> ab\n"),
        ("<details>\n<summary>ab</summary>\n\nc\n\n</details>\n", "&nbsp;\n\n<details>\n<summary>ab</summary>\n\nc\n\n</details>\n"),
    ] {
        let mut w = W::new(body);
        w.caret(0, 0);
        w.enter();
        assert_eq!(w.body(), written);
        w.typed("!");
        assert_eq!(w.body(), written.replacen("ab", "!ab", 1), "the caret stays with its text");
    }
}

#[test]
fn tab_in_code_inside_a_quote_types_a_tab() {
    for body in ["> ```\n> x\n> ```\n", ">```\n>x\n>```\n", "> [!NOTE]\n> ```\n> x\n> ```\n", "- a\n\n  > ```\n  > x\n  > ```\n"] {
        let mut w = W::new(body);
        let n = w.blocks().len() - 1;
        w.caret(n, 0);
        w.typed("\t");
        assert_eq!(w.blocks()[n]["markdown"], "\tx", "{body:?} {:?}", w.body());
    }
    // Tab-indented code in a hand-written quote is code.
    let mut w = W::new("> ```go\n> func a() {\n> \tb()\n> }\n> ```\n");
    assert_eq!(w.shape(), ["quote:0:", "code:1:func a() {\n\tb()\n}"]);
}

#[test]
fn at_l1_05_c_the_emoji_of_a_callout_starts_its_first_paragraph() {
    for eol in ["\n", "\r\n"] {
        let mut w = W::new(&"> [!NOTE]\n> a\n\ntail\n".replace('\n', eol));
        let callout = w.id(0);
        for (icon, written, text) in [("🎬", "> 🎬 a", "🎬 a"), ("🔥", "> 🔥 a", "🔥 a"), ("", "> a", "a")] {
            w.ok("block.setProps", json!({ "block": callout, "props": { "icon": icon } }));
            assert_eq!(w.body(), format!("> [!NOTE]\n{written}\n\ntail\n").replace('\n', eol));
            assert_eq!(w.blocks()[0]["markdown"], text);
            assert_eq!(w.blocks()[0]["icon"].as_str().unwrap_or(""), icon);
        }
    }
    // Under a callout that starts with a list the emoji has a paragraph of its own.
    let mut w = W::new("> [!TIP]\n> - x\n");
    let callout = w.id(0);
    w.ok("block.setProps", json!({ "block": callout, "props": { "icon": "🎬" } }));
    assert_eq!(w.body(), "> [!TIP]\n> 🎬 \n>\n> - x\n");
    assert_eq!(w.blocks()[0]["icon"], "🎬");
    // An emoji that no space follows, or a sign, is text.
    for body in ["> [!NOTE]\n> 🎬x\n", "> [!NOTE]\n> © a\n"] {
        assert_eq!(W::new(body).blocks()[0].get("icon"), None, "{body:?}");
    }
}

#[test]
fn an_emoji_on_the_mark_line_is_read_and_moves_at_the_next_change_of_the_callout() {
    let body = "> [!NOTE] 🎬\n> a\n> b\n\ntail\n";
    let mut w = W::new(body);
    assert_eq!(w.blocks()[0]["type"], "callout");
    assert_eq!(w.blocks()[0]["icon"], "🎬");
    assert_eq!(w.blocks()[0]["markdown"], "🎬 a\nb");
    let tail = w.id(1);
    w.ok("block.setText", json!({ "block": tail, "markdown": "end" }));
    assert_eq!(w.body(), body.replace("tail", "end"), "another block's change leaves it");
    let callout = w.id(0);
    w.ok("block.setProps", json!({ "block": callout, "props": { "kind": "tip" } }));
    assert_eq!(w.body(), "> [!TIP]\n> 🎬 a\n> b\n\nend\n");
    // Without a text, and before a list.
    for (body, text) in [("> [!NOTE] 🎬\n", "🎬 "), ("> [!NOTE] 🎬\n> - x\n", "🎬 ")] {
        let mut w = W::new(body);
        assert_eq!(w.blocks()[0]["markdown"], text, "{body:?}");
        let callout = w.id(0);
        w.ok("block.setProps", json!({ "block": callout, "props": { "kind": "tip" } }));
        assert!(w.body().starts_with("> [!TIP]\n> 🎬 "), "{:?}", w.body());
        assert_eq!(w.blocks()[0]["icon"], "🎬");
    }
    // Words on the mark line make a quote, and none of them is lost.
    let mut w = W::new("> [!NOTE] Careful now\n> a\n\ntail\n");
    assert_eq!(w.blocks()[0]["type"], "quote");
    assert_eq!(w.blocks()[0]["markdown"], "[!NOTE] Careful now\na");
    let quote = w.id(0);
    w.ok("block.setText", json!({ "block": quote, "markdown": "[!NOTE] Careful now\nb" }));
    assert!(w.body().contains("Careful now"), "{:?}", w.body());
}

#[test]
fn at_l1_05_f_enter_in_an_empty_last_paragraph_moves_it_out_of_its_container() {
    let holders = ["> q\n>\n> &nbsp;\n", "> [!TIP]\n> q\n>\n> &nbsp;\n", "<details>\n<summary>q</summary>\n\n&nbsp;\n\n</details>\n"];
    for body in holders {
        for eol in ["\n", "\r\n"] {
            let body = format!("{body}\nafter\n").replace('\n', eol);
            let mut w = W::new(&body);
            w.caret(1, 0);
            w.enter();
            let shape = w.shape();
            assert_eq!(&shape[1..], ["paragraph:0:", "paragraph:0:after"], "{body:?}");
            w.typed("!");
            assert_eq!(w.shape()[1], "paragraph:0:!", "the caret went with it");
            w.undo();
            w.undo();
            assert_eq!(w.body(), body);
        }
    }
    // One level at a time, as in lists; and only the last one.
    let mut w = W::new("> q\n>\n> > r\n> >\n> > &nbsp;\n");
    w.caret(2, 0);
    w.enter();
    assert_eq!(w.shape(), ["quote:0:q", "quote:1:r", "paragraph:1:"]);
    w.enter();
    assert_eq!(w.shape(), ["quote:0:q", "quote:1:r", "paragraph:0:"]);
    let mut w = W::new("- a\n\n  > q\n  >\n  > &nbsp;\n");
    w.caret(2, 0);
    w.enter();
    assert_eq!(w.shape(), ["bulleted:0:a", "quote:1:q", "paragraph:1:"]);
    let mut w = W::new("> q\n>\n> &nbsp;\n>\n> z\n");
    w.caret(1, 0);
    w.enter();
    assert_eq!(w.shape(), ["quote:0:q", "paragraph:1:", "paragraph:1:", "paragraph:1:z"]);
}

#[test]
fn lines_of_code_are_indented_with_the_indentation_the_block_uses() {
    for (code, from, to, indented) in [
        // None yet: four spaces.
        ("ab\ncd", 3, 3, "ab\n    cd"),
        // The smallest there is.
        ("a\n  b\n      c", 0, 0, "  a\n  b\n      c"),
        ("a\n\tb", 0, 0, "\ta\n\tb"),
        // The selected lines, the empty one left empty; a selection ending at a line start leaves it.
        ("ab\n\ncd\nef", 1, 5, "    ab\n\n    cd\nef"),
        ("ab\ncd", 0, 3, "    ab\ncd"),
        // The one space of a comment is no indentation.
        ("/**\n * a\n */\nf {\n    x\n}", 0, 0, "    /**\n * a\n */\nf {\n    x\n}"),
    ] {
        let mut w = W::new(&format!("> ```\n> {}\n> ```\n\ntail\n", code.replace('\n', "\n> ")));
        let block = w.id(1);
        w.ok("select.set", json!({ "block": block, "from": from, "to": to }));
        w.ok("text.indentLines", json!({}));
        assert_eq!(w.blocks()[1]["markdown"], indented, "{code:?}");
        assert!(w.body().ends_with("\n\ntail\n"));
        w.ok("text.outdentLines", json!({}));
        assert_eq!(w.blocks()[1]["markdown"], code, "{code:?}: and back");
    }
    // The caret stays with its character.
    let mut w = W::new("```\nab\n```\n");
    w.caret(0, 1);
    w.ok("text.indentLines", json!({}));
    w.typed("!");
    assert_eq!(w.blocks()[0]["markdown"], "    a!b");
    // Nothing to take away writes nothing; only code has lines to indent.
    let mut w = W::new("```\nab\n```\n\np\n");
    w.caret(0, 0);
    assert_eq!(w.ok("text.outdentLines", json!({}))["changed"], false);
    assert_eq!(w.body(), "```\nab\n```\n\np\n");
    w.caret(1, 0);
    assert_eq!(w.err("text.indentLines", json!({})).code.as_str(), "disabled");
}

/// A run of spaces as long as the page is no indentation: adding it to every line would take more
/// memory than there is.
#[test]
fn a_huge_run_of_spaces_is_not_the_indentation_of_the_lines() {
    let code = format!("{}x\n{}", " ".repeat(200_000), "a\n".repeat(20_000));
    let mut w = W::new(&format!("```\n{code}```\n"));
    let block = w.id(0);
    w.ok("select.set", json!({ "block": block, "from": 0, "to": code.chars().count() - 1 }));
    w.ok("text.indentLines", json!({}));
    assert!(w.body().len() < 2 * code.len(), "{} bytes", w.body().len());
    w.ok("edit.undo", json!({}));
    assert_eq!(w.body(), format!("```\n{code}```\n"), "one undo step");
}

#[test]
fn a_callouts_emoji_leaves_the_caret_where_it_is_in_the_text() {
    let mut w = W::new("> [!NOTE]\n> ab\n");
    w.caret(0, 1);
    let block = w.id(0);
    for (icon, typed) in [("🎬", "🎬 a1b"), ("❤️", "❤️ a12b"), ("", "a123b")] {
        w.ok("block.setProps", json!({ "block": block, "props": { "icon": icon } }));
        let digit = typed.chars().rfind(char::is_ascii_digit).unwrap();
        w.typed(&digit.to_string());
        assert_eq!(w.blocks()[0]["markdown"], typed);
    }
}

#[test]
fn a_block_without_text_is_chosen_as_a_whole_and_the_text_commands_find_no_caret() {
    let mut w = W::new("a\n\n---\n\n<div>x</div>\n");
    for n in [1, 2] {
        let id = w.id(n);
        w.ok("select.set", json!({ "block": id, "from": 0, "to": 0 }));
        assert_eq!(w.err("select.set", json!({ "block": id, "from": 0, "to": 1 })).details["length"], 0);
        for (command, params) in [
            ("text.insert", json!({ "text": "x" })),
            ("text.delete", json!({ "direction": "backward" })),
            ("text.splitBlock", json!({})),
            ("text.toggleMark", json!({ "mark": "bold" })),
        ] {
            assert_eq!(w.err(command, params).code.as_str(), "disabled", "{command}");
        }
    }
    assert_eq!(w.body(), "a\n\n---\n\n<div>x</div>\n");
}
