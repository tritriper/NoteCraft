//! Acceptance tests of US-L1-04, engine half: lists and to-dos through `page.get`, `block.*`,
//! `select.set` and `text.*` (AT-L1-04-a to -f). Every check reads the file back.

use std::path::PathBuf;

use notecraft_engine::{Actor, CmdError, Session};
use serde_json::{Value, json};

use crate::support::*;

struct W {
    _dir: TempDir,
    ws: PathBuf,
    s: Session,
    page: String,
    path: String,
    head: String,
}

impl W {
    /// A workspace with one page whose body is exactly `body`.
    fn new(body: &str) -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        let r = s.run("page.create", &json!({ "title": "T", "markdown": "seed" }), &Actor::app()).unwrap();
        let (page, path) = (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string());
        let text = std::fs::read_to_string(ws.join(&path)).unwrap();
        let head = text.split("seed").next().unwrap().to_string();
        std::fs::write(ws.join(&path), format!("{head}{body}")).unwrap();
        W { _dir: dir, ws, s, page, path, head }
    }

    fn ok(&mut self, id: &str, mut params: Value) -> Value {
        if id.starts_with("block.") || id == "select.set" || id == "page.get" {
            params["page"] = json!(self.page);
        }
        self.s.run(id, &params, &Actor::app()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn err(&mut self, id: &str, mut params: Value) -> CmdError {
        if id.starts_with("block.") {
            params["page"] = json!(self.page);
        }
        self.s.run(id, &params, &Actor::app()).expect_err("the command should fail")
    }

    fn body(&self) -> String {
        let text = std::fs::read_to_string(self.ws.join(&self.path)).unwrap();
        text.strip_prefix(&self.head).unwrap_or_else(|| panic!("front matter changed: {text:?}")).to_string()
    }

    fn blocks(&mut self) -> Vec<Value> {
        self.ok("page.get", json!({ "format": "blocks" }))["blocks"].as_array().unwrap().clone()
    }

    fn id(&mut self, n: usize) -> String {
        self.blocks()[n]["block"].as_str().unwrap().to_string()
    }

    /// The blocks as `type:depth:text`, the depth read from the `parent` links.
    fn shape(&mut self) -> Vec<String> {
        let blocks = self.blocks();
        let mut depth: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        blocks
            .iter()
            .map(|b| {
                let d = b["parent"].as_str().map_or(0, |p| depth[p] + 1);
                depth.insert(b["block"].as_str().unwrap().to_string(), d);
                let mut t = b["type"].as_str().unwrap().to_string();
                if b["checked"] == true {
                    t.push('+');
                }
                format!("{t}:{d}:{}", b["markdown"].as_str().unwrap())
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
}

#[test]
fn page_get_shows_each_item_as_a_block_with_its_parent() {
    let mut w = W::new("* a\n  * [x] b\n\n1) c\n");
    assert_eq!(w.shape(), ["bulleted:0:a", "todo+:1:b", "numbered:0:c"]);
    let blocks = w.blocks();
    assert_eq!(blocks[1]["parent"], blocks[0]["block"]);
    assert_eq!(blocks[0]["checked"], Value::Null);
}

// ---- AT-L1-04-a ----

#[test]
fn at_l1_04_a_indent_nests_under_the_previous_sibling_and_outdent_undoes_it() {
    let mut w = W::new("Intro\n\n- a\n- b\n  - c\n- d\n");
    let b = w.id(2);
    w.ok("block.indent", json!({ "block": b }));
    assert_eq!(w.body(), "Intro\n\n- a\n  - b\n    - c\n- d\n");
    assert_eq!(w.id(2), b, "the block keeps its id");
    w.ok("block.outdent", json!({ "block": b }));
    assert_eq!(w.body(), "Intro\n\n- a\n- b\n  - c\n- d\n");
    w.undo();
    w.undo();
    assert_eq!(w.body(), "Intro\n\n- a\n- b\n  - c\n- d\n");
}

#[test]
fn indent_on_a_first_item_or_outdent_at_top_level_is_disabled_and_changes_nothing() {
    let mut w = W::new("* a\n* b\n  * c\n\n## h\n\ntext\n");
    let before = w.body();
    for (command, n) in [("block.indent", 0), ("block.indent", 2), ("block.outdent", 0), ("block.indent", 4), ("block.outdent", 4)] {
        let block = w.id(n);
        let e = w.err(command, json!({ "block": block }));
        assert_eq!(e.code.as_str(), "disabled", "{command} on block {n}: {e}");
    }
    assert_eq!(w.body(), before);
}

#[test]
fn indent_stops_at_the_depth_limit() {
    let mut body: String = (0..32).map(|d| format!("{}- x\n", "  ".repeat(d))).collect();
    body.push_str(&format!("{}- y\n", "  ".repeat(31)));
    let mut w = W::new(&body);
    let last = w.id(32);
    assert_eq!(w.err("block.indent", json!({ "block": last })).code.as_str(), "disabled");
    assert_eq!(w.body(), body);
}

#[test]
fn a_stale_expected_rev_writes_nothing() {
    let mut w = W::new("- a\n- b\n- [ ] c\n");
    let before = w.body();
    let (b, c) = (w.id(1), w.id(2));
    for (command, params) in [
        ("block.indent", json!({ "block": b, "expectedRev": "nope" })),
        ("block.outdent", json!({ "block": b, "expectedRev": "nope" })),
        ("block.setChecked", json!({ "block": c, "checked": true, "expectedRev": "nope" })),
    ] {
        assert_eq!(w.err(command, params).code.as_str(), "conflict", "{command}");
    }
    assert_eq!(w.body(), before);
}

// ---- AT-L1-04-b ----

#[test]
fn at_l1_04_b_ticking_a_to_do_writes_an_x_and_only_a_to_do_can_be_ticked() {
    let mut w = W::new("keep  me\n\n* [ ] task\n* plain\n\n* untouched\n");
    let (task, plain) = (w.id(1), w.id(2));
    w.ok("block.setChecked", json!({ "block": task, "checked": true }));
    assert_eq!(w.body(), "keep  me\n\n* [x] task\n* plain\n\n* untouched\n");
    assert_eq!(w.blocks()[1]["checked"], true);
    let e = w.err("block.setChecked", json!({ "block": plain, "checked": true }));
    assert_eq!(e.code.as_str(), "invalid_params");
    w.undo();
    assert_eq!(w.body(), "keep  me\n\n* [ ] task\n* plain\n\n* untouched\n");
}

#[test]
fn ticking_with_the_same_state_keeps_the_bytes_and_records_no_step() {
    let mut w = W::new("* [ ] task\n");
    let task = w.id(0);
    let steps = w.s.history().len();
    w.ok("block.setChecked", json!({ "block": task, "checked": false }));
    assert_eq!(w.body(), "* [ ] task\n");
    assert_eq!(w.s.history().len(), steps);
}

#[test]
fn an_untouched_list_keeps_its_bytes_when_another_block_changes() {
    let body = "*   a\r\n    * [X] b\r\n\r\ntext\r\n\r\n5) c\r\n6) d\r\n";
    let mut w = W::new(body);
    let text = w.id(2);
    w.ok("block.setText", json!({ "block": text, "markdown": "new" }));
    assert_eq!(w.body(), body.replace("text", "new"));
    // A changed CRLF list is written with CRLF.
    let b = w.id(1);
    w.ok("block.setChecked", json!({ "block": b, "checked": false }));
    assert_eq!(w.body(), "*   a\r\n    * [ ] b\r\n\r\nnew\r\n\r\n5) c\r\n6) d\r\n");
}

// ---- AT-L1-04-c ----

#[test]
fn at_l1_04_c_enter_in_an_empty_item_makes_a_paragraph() {
    let mut w = W::new("- a\n- [ ] b\n");
    w.caret(1, 1);
    w.enter();
    assert_eq!(w.shape(), ["bulleted:0:a", "todo:0:b", "todo:0:"]);
    w.enter();
    assert_eq!(w.shape(), ["bulleted:0:a", "todo:0:b", "paragraph:0:"]);
    assert_eq!(w.body(), "- a\n- [ ] b\n\n&nbsp;\n");
    w.typed("done");
    assert_eq!(w.body(), "- a\n- [ ] b\n\ndone\n");
}

// ---- AT-L1-04-e ----

#[test]
fn at_l1_04_e_enter_in_an_empty_item_two_levels_deep_moves_out_one_level_at_a_time() {
    let mut w = W::new("- a\n  - b\n    - &nbsp;\n");
    let empty = w.id(2);
    w.caret(2, 0);
    w.enter();
    assert_eq!(w.shape(), ["bulleted:0:a", "bulleted:1:b", "bulleted:1:"]);
    w.enter();
    assert_eq!(w.shape(), ["bulleted:0:a", "bulleted:1:b", "bulleted:0:"]);
    w.enter();
    assert_eq!(w.shape(), ["bulleted:0:a", "bulleted:1:b", "paragraph:0:"]);
    assert_eq!(w.body(), "- a\n  - b\n\n&nbsp;\n");
    assert_eq!(w.id(2), empty, "the block keeps its id");
}

// ---- AT-L1-04-f ----

#[test]
fn at_l1_04_f_changing_one_item_of_a_loose_list_changes_only_its_lines() {
    let body = "* [ ] a\n\n* [ ] b\n\n* [ ] c\n";
    let mut w = W::new(body);
    let b = w.id(1);
    w.ok("block.setChecked", json!({ "block": b, "checked": true }));
    assert_eq!(w.body(), "* [ ] a\n\n* [x] b\n\n* [ ] c\n");
    w.ok("block.setText", json!({ "block": b, "markdown": "B" }));
    assert_eq!(w.body(), "* [ ] a\n\n* [x] B\n\n* [ ] c\n");
}

#[test]
fn other_items_keep_their_own_spelling_when_one_changes() {
    let body = "+   one\n      more\n\n\n+   two\n    + [X]  sub\n+ three\n";
    let mut w = W::new(body);
    let three = w.id(3);
    w.ok("block.setText", json!({ "block": three, "markdown": "3" }));
    assert_eq!(w.body(), body.replace("three", "3"));
    let crlf = "1) a\r\n\r\n2) b\r\n";
    let mut w = W::new(crlf);
    let b = w.id(1);
    w.ok("block.setText", json!({ "block": b, "markdown": "B" }));
    assert_eq!(w.body(), crlf.replace('b', "B"));
}

#[test]
fn a_new_item_takes_the_spacing_and_marker_of_its_neighbours() {
    let mut w = W::new("* a\n\n* b\n");
    let a = w.id(0);
    w.ok("block.insert", json!({ "type": "bulleted", "after": a, "markdown": "new" }));
    assert_eq!(w.body(), "* a\n\n* new\n\n* b\n");
    w.ok("block.insert", json!({ "type": "bulleted", "markdown": "end" }));
    assert_eq!(w.body(), "* a\n\n* new\n\n* b\n\n* end\n");
    w.ok("block.delete", json!({ "block": a }));
    assert_eq!(w.body(), "* new\n\n* b\n\n* end\n");
    let mut w = W::new("* a\n* b\n");
    let a = w.id(0);
    w.ok("block.insert", json!({ "type": "todo", "after": a, "markdown": "new" }));
    assert_eq!(w.body(), "* a\n* [ ] new\n* b\n");
}

#[test]
fn a_loose_numbered_list_is_renumbered_and_keeps_its_blank_lines() {
    let mut w = W::new("1) a\n\n2) b\n\n3) c\n");
    let a = w.id(0);
    w.ok("block.insert", json!({ "type": "numbered", "after": a, "markdown": "new" }));
    assert_eq!(w.body(), "1) a\n\n2) new\n\n3) b\n\n4) c\n");
    // Ten and over is one column wider: what is under the item moves with it.
    let mut w = W::new("9. a\n\n9. b\n   - child\n");
    let mut last = w.id(0);
    for n in 0..8 {
        last = w.ok("block.insert", json!({ "type": "numbered", "after": last, "markdown": n.to_string() }))["block"].as_str().unwrap().to_string();
    }
    assert!(w.body().ends_with("10. b\n    - child\n"), "{:?}", w.body());
    assert_eq!(w.shape().last().unwrap(), "bulleted:1:child");
}

/// The new empty item cannot stay a bare marker under its parent's text: only its line says so.
#[test]
fn at_l1_04_f_tab_after_enter_at_the_end_of_a_list_keeps_the_other_bytes() {
    for (body, last, changed) in [
        ("* a\n* b\n\n- keep\n", 1, "* a\n* b\n  * &nbsp;\n\n- keep\n"),
        ("- a\n\n- b\n- c\n", 2, "- a\n\n- b\n- c\n  - &nbsp;\n"),
        ("1) a\n2) b\n", 1, "1) a\n2) b\n   1) &nbsp;\n"),
    ] {
        let mut w = W::new(body);
        w.caret(last, 1);
        w.enter();
        let new = w.id(last + 1);
        w.ok("block.indent", json!({ "block": new }));
        assert_eq!(w.body(), changed);
    }
}

// ---- separate lists ----

#[test]
fn lists_that_were_separate_when_read_are_not_merged() {
    for (body, changed) in [("* keep\n\n- [ ] t\n", "* keep\n\n- [x] t\n"), ("* keep\n- [ ] t\n", "* keep\n\n- [x] t\n")] {
        let mut w = W::new(body);
        let t = w.id(1);
        w.ok("block.setChecked", json!({ "block": t, "checked": true }));
        assert_eq!(w.body(), changed);
    }
    let mut w = W::new("1) keep\n\n1. b\n");
    let b = w.id(1);
    w.ok("block.setText", json!({ "block": b, "markdown": "B" }));
    assert_eq!(w.body(), "1) keep\n\n1. B\n");
}

#[test]
fn numbered_lists_that_become_adjacent_are_renumbered() {
    let mut w = W::new("1. a\n\ntext\n\n1. b\n");
    let text = w.id(1);
    w.ok("block.delete", json!({ "block": text }));
    assert_eq!(w.body(), "1. a\n2. b\n");
    // Lists with different markers stay apart, each as it was.
    let mut w = W::new("* a\n\ntext\n\n- b\n");
    let text = w.id(1);
    w.ok("block.delete", json!({ "block": text }));
    assert_eq!(w.body(), "* a\n\n- b\n");
}

/// A link reference definition has no block of its own inside a list: the list is kept raw.
#[test]
fn a_reference_definition_in_a_list_is_never_dropped() {
    let body = "- [ ] a\n  - b\n\n  [r]: /x\n- c\n\nsee [r]\n";
    let mut w = W::new(body);
    assert!(w.shape()[0].starts_with("raw:0:"), "{:?}", w.shape());
    let see = w.id(1);
    w.ok("block.setText", json!({ "block": see, "markdown": "look [r]" }));
    assert_eq!(w.body(), body.replace("see", "look"));
}

#[test]
fn a_paragraph_inserted_after_a_nested_item_goes_after_the_whole_item() {
    let mut w = W::new("- a\n  - b\n  - c\n- d\n");
    let b = w.id(1);
    w.ok("block.insert", json!({ "type": "paragraph", "after": b, "markdown": "new" }));
    assert_eq!(w.shape(), ["bulleted:0:a", "bulleted:1:b", "bulleted:1:c", "paragraph:0:new", "bulleted:0:d"]);
}

/// SPEC "Delete blocks": without the block between them, the indented block would be read as part
/// of what comes before, so it is rewritten in its normal form and stays what it was.
#[test]
fn deleting_what_keeps_an_indented_block_out_of_a_list_rewrites_that_block() {
    for (before, indented, normal) in [
        ("- a", "    code\n      more", "```\ncode\n  more\n```"),
        ("- a", "    ```\n    in", "````\n```\nin\n````"),
        ("- a", "  p", "p"),
        ("- a", "  > q\n  > r", "> q\n> r"),
        ("* a", "  - b\n  - c", "- b\n- c"),
        // A list kept as written, and a footnote, take what is indented under them too.
        ("- a\n\n  [r]: /u", "    code", "```\ncode\n```"),
        ("t[^1]\n\n[^1]: note", "    code", "```\ncode\n```"),
    ] {
        let body = format!("{before}\n\nx\n\n{indented}\n\ntail\n");
        let mut w = W::new(&body);
        let kinds: Vec<String> = w.shape().iter().map(|s| s.split(':').next().unwrap().to_string()).collect();
        let x = (0..kinds.len()).find(|n| w.blocks()[*n]["markdown"] == "x").unwrap();
        let id = w.id(x);
        w.ok("block.delete", json!({ "block": id }));
        assert_eq!(w.body(), format!("{before}\n\n{normal}\n\ntail\n"), "{indented:?}");
        assert_eq!(w.blocks().len(), kinds.len() - 1, "only the deleted block is gone: {:?}", w.shape());
        w.ok("edit.undo", json!({}));
        assert_eq!(w.body(), body, "one step");
    }
}

#[test]
fn a_backspace_that_removes_the_empty_block_before_rewrites_the_indented_block_too() {
    let mut w = W::new("- a\n\n&nbsp;\n\n  p\n");
    w.caret(2, 0);
    w.ok("text.delete", json!({ "direction": "backward" }));
    assert_eq!(w.body(), "- a\n\np\n");
}

/// Deletes the block `x` of `body`; the body afterwards, or the refusal (with the file unchanged).
fn delete_block(body: &str, x: &str) -> Result<String, CmdError> {
    let mut w = W::new(body);
    let n = (0..w.blocks().len()).find(|n| w.blocks()[*n]["markdown"] == x).unwrap_or_else(|| panic!("no {x:?} in {body:?}"));
    let id = w.id(n);
    match w.s.run("block.delete", &json!({ "page": w.page, "block": id }), &Actor::app()) {
        Ok(_) => Ok(w.body()),
        Err(e) => {
            assert_eq!(w.body(), body, "a refusal writes nothing: {e}");
            Err(e)
        }
    }
}

/// The inputs of the review of gate-2.13, each with its whole result.
#[test]
fn deleting_keeps_every_byte_the_normal_form_does_not_have_to_change() {
    for (body, x, after) in [
        // CRLF stays CRLF.
        ("- a\r\n\r\nx\r\n\r\n    code\r\n", "x", "- a\r\n\r\n```\r\ncode\r\n```\r\n"),
        ("- a\r\n\r\nx\r\n\r\n  > q\r\n  > r\r\n", "x", "- a\r\n\r\n> q\r\n> r\r\n"),
        // Every line of a paragraph loses its indentation; no entity is written.
        ("- a\n\nx\n\n  p1\n  p2\n", "x", "- a\n\np1\np2\n"),
        ("- a\n\nx\n\n  p1\n      - p2\n", "x", "- a\n\np1\n\\- p2\n"),
        // A tab that crosses the indentation keeps the columns past it.
        ("- a\n\nx\n\n  ```make\n\trecipe\n  ```\n", "x", "- a\n\n```make\n  recipe\n```\n"),
        ("- x\n\ny\n\n  * a\n\n    second\n\n\t* b\n", "y", "- x\n\n* a\n\n  second\n\n  * b\n"),
        ("- x\n\ny\n\n  * a\n\t* b\n", "y", "- x\n\n* a\n  * b\n"),
        // One item of a list that goes away counts like any block.
        ("9. a\n10. b\n\n   p\n", "b", "1. a\n\np\n"),
        // Indented definitions that become neighbours are no reason to refuse.
        ("  [a]: /1\n\nx\n\n  [b]: /2\n", "x", "  [a]: /1\n\n  [b]: /2\n"),
        // A lone CR ends a line too.
        ("- a\r\rx\r\r  p1\r  p2\r", "x", "- a\r\rp1\rp2\r"),
        ("- a\r\rx\r\r  > q\r  > r\r", "x", "- a\r\r> q\r> r\r"),
        // One stray CR does not turn the other line ends into CRs.
        ("- a\n\nx\n\n  p1\n  p2\r  p3\n", "x", "- a\n\np1\np2\np3\n"),
        // The first item of a list that goes away leaves the rest of the list in between.
        ("10. a\n11. b\n\n   p\n", "a", "1. b\n\np\n"),
    ] {
        assert_eq!(delete_block(body, x).map_err(|e| e.message), Ok(after.to_string()), "{body:?}");
    }
}

/// Without another form that reads the same, nothing is written: two blocks of code do not become
/// one because they start with a bracket, and a comment does not become text.
#[test]
fn a_deletion_that_would_change_what_the_next_block_says_is_refused() {
    for body in ["    [server]\n\nx\n\n    [client]\n", "- a\n\nx\n\n  p\n    <!-- private note -->\n", "- a\n\nx\n\n  p\n    <div>y</div>\n"] {
        match delete_block(body, "x") {
            Err(e) => assert_eq!(e.details["reason"], json!("unrepresentable"), "{body:?}: {e}"),
            // Written after all: then as blocks that say the same, none of them escaped or joined.
            Ok(after) => {
                assert!(!after.contains('\\'), "{after:?}");
                assert_eq!(after.matches("```").count(), 2, "{after:?}");
            }
        }
    }
}

/// Every kind of indented block after everything that can take it in, in every line ending:
/// either it is written in its normal form, or nothing is written.
#[test]
fn deleting_the_separator_before_an_indented_block_keeps_it_what_it_was_or_is_refused() {
    let befores = [("list", "- a"), ("footnote", "t[^1]\n\n[^1]: note"), ("raw list", "- a\n\n  [r]: /u")];
    let blocks = [
        ("  p", "p"),
        ("  p1\n  p2\n  p3", "p1\np2\np3"),
        ("  ```\n\tx\n  \ty\n  ```", "```\n  x\n\ty\n```"),
        ("    code\n    \tmore", "```\ncode\n\tmore\n```"),
        ("  * b\n    * c", "* b\n  * c"),
        ("  * b\n\t* c", "* b\n  * c"),
    ];
    for (what, before) in befores {
        for (indented, normal) in blocks {
            for eol in ["\n", "\r\n", "\r"] {
                let lines = |s: &str| s.replace('\n', eol);
                let body = lines(&format!("{before}\n\nx\n\n{indented}\n"));
                match delete_block(&body, "x") {
                    // A footnote takes in only what is indented four columns: the rest stays as
                    // written.
                    Ok(after) => {
                        let kept = if what == "footnote" && !indented.starts_with("    ") { indented } else { normal };
                        assert_eq!(after, lines(&format!("{before}\n\n{kept}\n")), "{what} {indented:?} {eol:?}");
                    }
                    // Without a form: a list after a list kept as written (the two read as one),
                    // and fenced code among lone CRs, which the Markdown parser does not read.
                    Err(e) => assert!(
                        (indented.starts_with("  * ") && what != "footnote") || (eol == "\r" && normal.starts_with("```")),
                        "{what} {indented:?} {eol:?}: {e}"
                    ),
                }
            }
        }
    }
}

/// A deletion that cannot be saved gives up after the blocks next to it, however long the page.
#[test]
fn a_long_page_of_indented_blocks_after_a_hopeless_deletion_is_refused() {
    let body = format!("- a\n\n  [r]: /u\n\nx\n\n  - b\n\n{}", "  p\n\n".repeat(2_000));
    let e = delete_block(&body, "x").expect_err("refused");
    assert_eq!(e.details.get("reason"), Some(&json!("unrepresentable")), "{e}");
}

#[test]
fn definitions_that_become_neighbours_do_not_stop_a_deletion() {
    let mut w = W::new("- [a] [b]\n\n[a]: /1\n\nx\n\n[b]: /2\n");
    let x = (0..w.blocks().len()).find(|n| w.blocks()[*n]["markdown"] == "x").unwrap();
    let id = w.id(x);
    w.ok("block.delete", json!({ "block": id }));
    assert_eq!(w.body(), "- [a] [b]\n\n[a]: /1\n\n[b]: /2\n");
}

#[test]
fn a_list_mark_that_cannot_convert_is_typed_as_text() {
    let mut w = W::new("x\n\n    code\n");
    w.caret(0, 0);
    w.typed("- ");
    assert_eq!(w.shape(), ["paragraph:0:- x", "code:0:code"]);
}

#[test]
fn enter_splits_an_item_into_the_same_type_unchecked() {
    let mut w = W::new("- [x] HelloWorld\n");
    w.caret(0, 5);
    w.enter();
    assert_eq!(w.body(), "- [x] Hello\n- [ ] World\n");
    // At the start of an item an empty one goes before it.
    w.caret(1, 0);
    w.enter();
    assert_eq!(w.shape(), ["todo+:0:Hello", "todo:0:", "todo:0:World"]);
    // In an item with children the new one is its first child, and they stay together.
    let mut w = W::new("1. a\n   1. b\n");
    w.caret(0, 1);
    w.enter();
    assert_eq!(w.shape(), ["numbered:0:a", "numbered:1:", "numbered:1:b"]);
}

// ---- AT-L1-04-d ----

#[test]
fn at_l1_04_d_an_item_inserted_in_the_middle_renumbers_the_list_from_one() {
    let mut w = W::new("3. one\n3. two\n3. three\n\ntail\n");
    let one = w.id(0);
    w.ok("block.insert", json!({ "type": "numbered", "after": one, "markdown": "new" }));
    assert_eq!(w.body(), "1. one\n2. new\n3. two\n4. three\n\ntail\n");
    w.caret(1, 3);
    w.enter();
    assert_eq!(w.body(), "1. one\n2. new\n3.\n4. two\n5. three\n\ntail\n");
}

// ---- block.insert / turnInto / delete ----

#[test]
fn block_insert_adds_the_three_list_types_under_a_parent_or_after_a_subtree() {
    let mut w = W::new("- a\n  - b\n- c\n");
    let a = w.id(0);
    w.ok("block.insert", json!({ "type": "todo", "parent": a, "markdown": "last child", "props": { "checked": true } }));
    assert_eq!(w.body(), "- a\n  - b\n  - [x] last child\n- c\n");
    w.ok("block.insert", json!({ "type": "bulleted", "after": a, "markdown": "after a" }));
    assert_eq!(w.body(), "- a\n  - b\n  - [x] last child\n- after a\n- c\n");
    w.ok("block.insert", json!({ "type": "numbered", "markdown": "end" }));
    assert_eq!(w.shape().last().unwrap(), "numbered:0:end");
    let before = w.body();
    for params in [
        json!({ "type": "bulleted", "props": { "checked": true } }),
        json!({ "type": "heading", "parent": a, "props": { "level": 2 } }),
        json!({ "type": "todo", "props": { "level": 2 } }),
    ] {
        assert_eq!(w.err("block.insert", params).code.as_str(), "invalid_params");
    }
    assert_eq!(w.body(), before);
}

#[test]
fn turning_an_item_with_children_into_a_paragraph_moves_the_children_out_after_it() {
    let mut w = W::new("- a\n- b\n  - c\n    - d\n- e\n");
    let b = w.id(1);
    w.ok("block.turnInto", json!({ "block": b, "type": "paragraph" }));
    assert_eq!(w.body(), "- a\n\nb\n\n- c\n  - d\n- e\n");
    assert_eq!(w.id(1), b);
    w.ok("block.turnInto", json!({ "block": b, "type": "todo" }));
    assert_eq!(w.shape(), ["bulleted:0:a", "todo:0:b", "bulleted:0:c", "bulleted:1:d", "bulleted:0:e"]);
    w.ok("block.turnInto", json!({ "block": b, "type": "numbered" }));
    assert_eq!(w.body(), "- a\n\n1. b\n\n- c\n  - d\n- e\n");
}

#[test]
fn deleting_an_item_deletes_its_children() {
    let mut w = W::new("- a\n  - b\n    - c\n- d\n");
    let b = w.id(1);
    w.ok("block.delete", json!({ "block": b }));
    assert_eq!(w.body(), "- a\n- d\n");
}

// ---- text.delete ----

#[test]
fn backspace_at_the_start_of_an_item_makes_a_paragraph_and_again_merges_it() {
    let mut w = W::new("- a\n- [ ] b\n");
    w.caret(1, 0);
    w.backspace();
    assert_eq!(w.body(), "- a\n\nb\n");
    w.backspace();
    assert_eq!(w.body(), "- ab\n");
}

// ---- Markdown shortcuts ----

#[test]
fn list_shortcuts_convert_a_paragraph_as_their_own_undo_step() {
    for (marker, kind, written) in [
        ("-", "bulleted", "- x\n"),
        ("*", "bulleted", "- x\n"),
        ("1.", "numbered", "1. x\n"),
        ("[]", "todo", "- [ ] x\n"),
        ("[ ]", "todo", "- [ ] x\n"),
    ] {
        let mut w = W::new("&nbsp;\n");
        w.caret(0, 0);
        w.typed(marker);
        w.typed(" ");
        assert_eq!(w.shape(), [format!("{kind}:0:")], "{marker:?}");
        w.typed("x");
        assert_eq!(w.body(), written, "{marker:?}");
        w.undo();
        w.undo();
        assert_eq!(w.shape(), [format!("paragraph:0:{marker} ")], "one undo gives the typed characters back");
    }
    // Not at the start of a paragraph: just text.
    let mut w = W::new("- a\n\n## h\n");
    w.caret(0, 0);
    w.typed("- ");
    w.caret(1, 0);
    w.typed("- ");
    assert_eq!(w.shape(), ["bulleted:0:- a", "heading:0:- h"]);
}

/// What the file cannot keep is refused, never written as something else.
#[test]
fn a_write_that_would_change_another_block_is_refused() {
    let mut w = W::new("x\n\n    code\n");
    let before = w.body();
    let x = w.id(0);
    let e = w.err("block.turnInto", json!({ "block": x, "type": "bulleted" }));
    assert_eq!(e.code.as_str(), "invalid_params", "{e}");
    assert!(e.message.contains("code"), "the message names what is in the way: {e}");
    assert_eq!(w.body(), before);
}

/// A block kept as written that is not indented has no other form: the deletion is refused, and
/// the message says what is in the way.
#[test]
fn a_refused_delete_says_what_is_in_the_way() {
    let body = "- a\n\n  [r]: /u\n\nx\n\n- b\n";
    let mut w = W::new(body);
    let x = w.id(1);
    let e = w.err("block.delete", json!({ "block": x }));
    assert_eq!(e.details.get("reason"), Some(&json!("unrepresentable")), "{e}");
    assert!(e.message.contains("block kept as written"), "{e}");
    assert_eq!(w.body(), body);
}

#[test]
fn a_list_the_model_cannot_hold_stays_one_raw_block() {
    let mut w = W::new("- a\n\n  ## heading\n");
    assert_eq!(w.shape(), ["raw:0:- a\n\n  ## heading"]);
}

#[test]
fn spaces_typed_in_an_item_with_children_are_kept() {
    let mut w = W::new("- a\n  - b\n");
    w.caret(0, 1);
    w.typed(" c ");
    assert_eq!(w.body(), "- a c \n  - b\n");
    w.typed("d");
    assert_eq!(w.shape(), ["bulleted:0:a c d", "bulleted:1:b"]);
}

/// Each item is a block, so a section with a list gives, and replaces, one block per item.
#[test]
fn the_items_of_a_list_in_a_section_are_blocks_of_that_section() {
    let mut w = W::new("## A\n\n- a\n  - b\n\n## B\n\n- c\n");
    let read = w.ok("page.get", json!({ "format": "blocks", "section": "A" }));
    let texts: Vec<_> = read["blocks"].as_array().unwrap().iter().map(|b| b["markdown"].as_str().unwrap()).collect();
    assert_eq!(texts, ["A", "a", "b"]);
    let page = w.page.clone();
    let done = w.ok("section.replace", json!({ "page": page, "heading": "A", "markdown": "- [ ] new\n" }));
    assert_eq!(done["replacedBlocks"], json!(2));
    assert_eq!(w.shape(), ["heading:0:A", "todo:0:new", "heading:0:B", "bulleted:0:c"]);
}
