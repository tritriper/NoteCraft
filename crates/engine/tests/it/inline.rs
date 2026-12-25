//! Acceptance tests of US-L1-14, engine half: `text.toggleMark` and `text.setLink` on the
//! selection `select.set` makes. Offsets are characters of the block's Markdown. Every check reads
//! the file back.

use std::path::PathBuf;

use notecraft_engine::{Actor, CmdError, ErrorCode, Session};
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

    fn run(&mut self, id: &str, params: Value) -> Result<Value, CmdError> {
        self.s.run(id, &params, &Actor::app())
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.run(id, params.clone()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn body(&self) -> String {
        let text = std::fs::read_to_string(self.ws.join(&self.path)).unwrap();
        text.strip_prefix(&self.head).unwrap_or_else(|| panic!("front matter changed: {text:?}")).to_string()
    }

    fn blocks(&mut self) -> Vec<Value> {
        self.ok("page.get", json!({ "page": self.page, "format": "blocks" }))["blocks"].as_array().unwrap().clone()
    }

    fn text(&mut self, n: usize) -> String {
        self.blocks()[n]["markdown"].as_str().unwrap().to_string()
    }

    fn select(&mut self, n: usize, from: usize, to: usize) {
        let block = self.blocks()[n]["block"].clone();
        self.ok("select.set", json!({ "page": self.page, "block": block, "from": from, "to": to }));
    }

    /// Selects the first occurrence of `what` in the Markdown of block `n`.
    fn select_text(&mut self, n: usize, what: &str) {
        let text = self.text(n);
        let at = text.find(what).unwrap_or_else(|| panic!("{what:?} not in {text:?}"));
        let from = text[..at].chars().count();
        self.select(n, from, from + what.chars().count());
    }

    /// The characters the session's selection covers in block `n`.
    fn selected(&mut self, n: usize) -> String {
        let sel = self.s.selection().unwrap();
        self.text(n).chars().skip(sel.from).take(sel.to - sel.from).collect()
    }

    fn mark(&mut self, mark: &str) -> Value {
        self.ok("text.toggleMark", json!({ "mark": mark }))
    }

    fn link(&mut self, url: Value) -> Value {
        self.ok("text.setLink", json!({ "url": url }))
    }
}

#[test]
fn at_l1_14_a_toggle_mark_writes_the_delimiters_and_again_removes_them() {
    for (mark, open) in [("bold", "**"), ("italic", "*"), ("strike", "~~"), ("code", "`")] {
        let mut w = W::new("one two three\n");
        w.select_text(0, "two");
        w.mark(mark);
        assert_eq!(w.body(), format!("one {open}two{open} three\n"), "{mark}");
        assert!(w.selected(0).contains("two"), "the selection stays on the text");
        w.mark(mark);
        assert_eq!(w.body(), "one two three\n", "{mark}");
        assert_eq!(w.selected(0), "two");
    }
}

#[test]
fn toggle_is_on_when_any_part_lacks_the_mark_and_off_when_all_has_it() {
    let mut w = W::new("**one** two\n");
    w.select(0, 0, 11);
    w.mark("bold");
    assert_eq!(w.body(), "**one two**\n");
    w.mark("bold");
    assert_eq!(w.body(), "one two\n");
    // Part of a mark comes off, the rest keeps it.
    let mut w = W::new("**one two three**\n");
    w.select_text(0, "two");
    w.mark("bold");
    assert_eq!(w.body(), "**one** two **three**\n");
}

#[test]
fn a_selection_that_ends_in_spaces_marks_the_words_only() {
    let mut w = W::new("one two three\n");
    w.select(0, 3, 8);
    w.mark("bold");
    assert_eq!(w.body(), "one **two** three\n");
}

#[test]
fn marks_work_in_headings_and_list_items_and_one_undo_takes_them_back() {
    let mut w = W::new("## A title\n\n- first item\n- second item\n");
    w.select_text(0, "title");
    w.mark("italic");
    w.select_text(2, "second");
    w.mark("strike");
    assert_eq!(w.body(), "## A *title*\n\n- first item\n- ~~second~~ item\n");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.body(), "## A *title*\n\n- first item\n- second item\n");
}

#[test]
fn a_marked_block_leaves_the_other_blocks_and_crlf_as_they_were() {
    let mut w = W::new("__kept__  as   is\r\n\r\nsecond line\r\n\r\n* _a_\r\n");
    w.select_text(1, "line");
    w.mark("bold");
    assert_eq!(w.body(), "__kept__  as   is\r\n\r\nsecond **line**\r\n\r\n* _a_\r\n");
}

#[test]
fn at_l1_14_b_set_link_writes_the_url_link_replaces_it_and_null_removes_it() {
    let mut w = W::new("see the site now\n");
    w.select_text(0, "the site");
    w.link(json!("https://example.com/a_(b)"));
    assert_eq!(w.body(), "see [the site](https://example.com/a_(b)) now\n");
    w.link(json!("https://example.org/x y)"));
    assert_eq!(w.body(), "see [the site](https://example.org/x%20y%29) now\n");
    w.link(Value::Null);
    assert_eq!(w.body(), "see the site now\n");
    assert_eq!(w.selected(0), "the site");
}

#[test]
fn a_link_with_no_selection_is_inserted_at_the_caret_and_a_caret_in_a_link_edits_it() {
    let mut w = W::new("go \n\n[here](https://a.example) too\n");
    w.select(0, 2, 2);
    w.link(json!("https://example.com"));
    assert_eq!(w.text(0), "go[https://example.com](https://example.com) ");
    w.select(1, 3, 3);
    w.link(json!("https://b.example"));
    assert_eq!(w.text(1), "[here](https://b.example) too");
    w.select(1, 3, 3);
    w.link(Value::Null);
    assert_eq!(w.text(1), "here too");
}

#[test]
fn set_link_to_a_page_writes_the_relative_path_of_its_file() {
    let mut w = W::new("see notes\n");
    let other = w.ok("page.create", json!({ "title": "Other (draft)" }));
    let (id, path) = (other["page"].as_str().unwrap().to_string(), other["path"].as_str().unwrap().to_string());
    w.select_text(0, "notes");
    w.ok("text.setLink", json!({ "page": id }));
    assert_eq!(w.body(), format!("see [notes]({})\n", path.strip_prefix("pages/").unwrap()));
    w.select(0, 3, 3);
    w.ok("text.setLink", json!({ "page": id }));
    assert!(w.text(0).starts_with("see[Other (draft)]("), "{}", w.text(0));
    let e = w.run("text.setLink", json!({ "page": "01M893HJ58FX5VSA9MX81KQ3TV" })).unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
}

#[test]
fn at_l1_14_c_bold_inside_italic_is_the_same_after_reopening() {
    let mut w = W::new("one two three\n");
    w.select(0, 0, 13);
    w.mark("italic");
    w.select_text(0, "two");
    w.mark("bold");
    assert_eq!(w.body(), "*one **two** three*\n");
    // A new session reads the file.
    let project = w.ws.parent().unwrap().to_path_buf();
    w.ok("workspace.close", json!({}));
    w.s = Session::new(registry());
    w.ok("workspace.open", path_param(&project));
    assert_eq!(w.text(0), "*one **two** three*");
    // Both marks are still there: each comes off on its own.
    w.select_text(0, "two");
    w.mark("bold");
    assert_eq!(w.body(), "*one two three*\n");
    w.select(0, 0, 15);
    w.mark("italic");
    assert_eq!(w.body(), "one two three\n");
}

#[test]
fn marks_need_a_caret_and_bad_input_changes_nothing() {
    let mut w = W::new("some text\n\n> quote\n");
    let e = w.run("text.toggleMark", json!({ "mark": "bold" })).unwrap_err();
    assert_eq!(e.code, ErrorCode::Disabled, "{e}");
    w.select_text(0, "text");
    for params in [json!({ "mark": "underline" }), json!({})] {
        assert_eq!(w.run("text.toggleMark", params).unwrap_err().code, ErrorCode::InvalidParams);
    }
    for params in [
        json!({}),
        json!({ "url": "" }),
        json!({ "url": "javascript:alert(1)" }),
        json!({ "url": " JaVa\tScript:x" }),
        json!({ "url": "data:text/html,x" }),
        json!({ "url": "a\nb" }),
        json!({ "url": "https://a.example", "page": "01M893HJ58FX5VSA9MX81KQ3TV" }),
        json!({ "url": "a".repeat(20_000) }),
    ] {
        let e = w.run("text.setLink", params.clone()).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidParams, "{params} {e}");
    }
    assert_eq!(w.body(), "some text\n\n> quote\n");
}

#[test]
fn a_mark_that_markdown_cannot_hold_is_refused_and_nothing_changes() {
    let mut w = W::new("a ![img](x.png) b\n\n![i](y.png) c\n");
    w.select(0, 0, 17);
    let e = w.run("text.toggleMark", json!({ "mark": "code" })).unwrap_err();
    assert_eq!(e.details["reason"], "unrepresentable", "{e}");
    assert_eq!(w.body(), "a ![img](x.png) b\n\n![i](y.png) c\n");
}

#[test]
fn a_whole_paragraph_link_to_an_address_holding_attachments_stays_a_link() {
    let mut w = W::new("report\n");
    w.select_text(0, "report");
    w.link(json!("https://example.com/attachments/report.pdf"));
    assert_eq!(w.body(), "[report](https://example.com/attachments/report.pdf)\n");
    assert_eq!(w.blocks()[0]["type"], "paragraph");
}

#[test]
fn a_change_that_would_leave_a_link_or_an_image_as_literal_text_writes_nothing() {
    for (body, change) in [("**![i](a.png) caption**\n", None), ("report\n", Some("../attachments/report.pdf"))] {
        let mut w = W::new(body);
        let len = w.text(0).chars().count();
        w.select(0, 0, len);
        let e = match change {
            Some(url) => w.run("text.setLink", json!({ "url": url })),
            None => w.run("text.toggleMark", json!({ "mark": "bold" })),
        }
        .unwrap_err();
        assert_eq!(e.details["reason"], "unrepresentable", "{body:?} {e}");
        assert_eq!(w.body(), body);
    }
}

#[test]
fn a_reference_link_defined_elsewhere_on_the_page_is_changed_not_doubled() {
    let mut w = W::new("read [docs][1] now\n\n[1]: https://d.example\n");
    w.select_text(0, "do");
    w.link(json!("https://e.example"));
    assert_eq!(w.body(), "read [docs](https://e.example) now\n\n[1]: https://d.example\n");
}

fn type_text(w: &mut W, text: &str) {
    for c in text.chars() {
        w.ok("text.insert", json!({ "text": c.to_string() }));
    }
}

#[test]
fn at_l1_14_d_a_mark_at_a_caret_is_armed_for_the_next_typed_text() {
    let mut w = W::new("one  end\n");
    w.select(0, 4, 4);
    let before = w.body();
    let r = w.mark("bold");
    assert_eq!(r["armed"], true, "{r}");
    assert!(r["rev"].is_string());
    assert_eq!(w.body(), before, "nothing is written");
    assert!(!w.s.can_undo() || w.s.history().iter().all(|h| h.command != "text.toggleMark"));
    assert!(!w.s.armed_marks(&Actor::app()).is_empty());
    type_text(&mut w, "two words");
    assert_eq!(w.body(), "one **two words** end\n");
    assert!(w.s.armed_marks(&Actor::app()).is_empty(), "carried once");
}

#[test]
fn several_marks_can_be_armed_and_a_second_press_disarms_one() {
    let mut w = W::new("x \n");
    w.select(0, 1, 1);
    assert_eq!(w.mark("bold")["armed"], true);
    assert_eq!(w.mark("italic")["armed"], true);
    assert_eq!(w.mark("strike")["armed"], true);
    assert_eq!(w.mark("strike")["armed"], false);
    type_text(&mut w, "y");
    let text = w.text(0);
    assert!(text.contains('y') && text.contains("**") && !text.contains("~~"), "{text}");
    w.select_text(0, "y");
    w.mark("bold");
    w.mark("italic");
    assert_eq!(w.text(0), "xy ", "both marks were on it");
    // Inside marked text the same press turns the mark off for what is typed next.
    let mut w = W::new("**ab**\n");
    w.select(0, 4, 4);
    assert_eq!(w.mark("bold")["armed"], true);
    assert_eq!(w.s.armed_marks(&Actor::app()), [("bold", false)]);
    type_text(&mut w, "c");
    assert_eq!(w.body(), "**ab**c\n");
}

#[test]
fn an_armed_mark_is_dropped_by_a_caret_move_another_command_or_another_client() {
    let plain = |drop: &dyn Fn(&mut W)| {
        let mut w = W::new("one two\n\nlast\n");
        w.select(0, 3, 3);
        w.mark("bold");
        drop(&mut w);
        assert!(w.s.armed_marks(&Actor::app()).is_empty());
        w.select(0, 3, 3);
        type_text(&mut w, "Z");
        assert!(!w.body().contains("**"), "{}", w.body());
    };
    // Moved away and back: still dropped, and nothing was written by arming.
    plain(&|w| {
        w.select(0, 1, 1);
        w.select(0, 3, 3);
    });
    plain(&|w| {
        let block = w.blocks()[1]["block"].clone();
        w.ok("block.setText", json!({ "page": w.page, "block": block, "markdown": "changed" }));
    });
    plain(&|w| {
        let other = Actor::mcp(Some("other"));
        w.s.run("page.create", &json!({ "title": "O" }), &other).unwrap();
    });
    // Another client's text at the caret does not take the mark.
    let mut w = W::new("one two\n");
    w.select(0, 3, 3);
    w.mark("bold");
    w.s.run("text.insert", &json!({ "text": "Z" }), &Actor::mcp(None)).unwrap();
    assert_eq!(w.body(), "oneZ two\n");
    // Changed outside: the caret is no longer in the text it was armed in.
    let mut w = W::new("one two\n");
    w.select(0, 3, 3);
    w.mark("bold");
    std::fs::write(w.ws.join(&w.path), format!("{}one two three\n", w.head)).unwrap();
    w.ok("workspace.rescan", json!({}));
    assert!(w.s.armed_marks(&Actor::app()).is_empty());
    // A read, and the same selection set again, keep it.
    let mut w = W::new("one two\n");
    w.select(0, 3, 3);
    w.mark("bold");
    w.ok("link.list", json!({}));
    w.select(0, 3, 3);
    type_text(&mut w, "Z");
    assert_eq!(w.body(), "one**Z** two\n");
}

#[test]
fn a_space_keeps_the_mark_armed_for_the_word_after_it() {
    let mut w = W::new("a\n");
    w.select(0, 1, 1);
    w.mark("bold");
    type_text(&mut w, " b");
    assert_eq!(w.body(), "a **b**\n");
    let mut w = W::new("a \n");
    w.select(0, 1, 1);
    w.mark("code");
    type_text(&mut w, "b");
    assert!(w.body().contains("`b`"), "{}", w.body());
}

#[test]
fn set_link_refuses_the_schemes_that_run_something_and_writes_a_file_address() {
    let mut w = W::new("word\n");
    w.select_text(0, "word");
    for url in ["javascript:alert(1)", "VBScript:x", "data:text/html,x", "&#106;avascript:x", "%6Aavascript:x", " java\tscript:x"] {
        let e = w.run("text.setLink", json!({ "url": url })).unwrap_err();
        assert_eq!(e.details["reason"], "scheme", "{url} {e}");
    }
    assert_eq!(w.body(), "word\n");
    w.link(json!("file:///tmp/x"));
    assert_eq!(w.body(), "[word](file:///tmp/x)\n");
}

#[test]
fn one_undo_removes_the_armed_word_with_its_marks_in_multi_byte_and_crlf_text() {
    let body = "é 🎬  fin\r\n\r\nnext\r\n";
    let mut w = W::new(body);
    w.select(0, 4, 4);
    w.mark("bold");
    w.mark("italic");
    type_text(&mut w, "né");
    let written = w.body();
    assert!(written.starts_with("é 🎬 ") && written.contains("né") && written.contains("**"), "{written:?}");
    assert_eq!(written.matches("\r\n").count(), 3, "{written:?}");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.body(), body);
}

#[test]
fn the_armed_marks_are_those_of_the_client_that_armed_them() {
    let mut w = W::new("one two\n");
    w.select(0, 3, 3);
    w.s.run("text.toggleMark", &json!({ "mark": "bold" }), &Actor::mcp(None)).unwrap();
    assert!(w.s.armed_marks(&Actor::app()).is_empty());
    assert_eq!(w.s.armed_marks(&Actor::mcp(None)), [("bold", true)]);
}

// ---- the signs are hidden (AT-L1-14-f, g) ----

/// The text block `n` shows and whether any of it has a mark or a link.
fn look(w: &mut W, n: usize) -> (String, bool) {
    let shown = notecraft_md::shown(&w.text(n), "");
    let styled = shown.runs().iter().any(|r| r.link || r.marks != notecraft_md::Marks::NONE);
    (shown.text().to_string(), styled)
}

fn delete(w: &mut W, direction: &str, unit: &str) {
    w.ok("text.delete", json!({ "direction": direction, "unit": unit }));
}

/// Types `text` one key at a time, as the window does.
fn keys(w: &mut W, text: &str) {
    for c in text.chars() {
        w.ok("text.insert", json!({ "text": c.to_string(), "typed": true }));
    }
}

#[test]
fn at_l1_14_f_deleting_the_last_letter_of_a_format_removes_its_signs() {
    // Backspace, from either side of the closing sign; Delete before the letter; a selection.
    for (from, to, direction) in [(5, 5, "backward"), (7, 7, "backward"), (2, 2, "forward"), (4, 4, "forward"), (4, 5, "backward")] {
        let mut w = W::new("a **b** c\n");
        w.select(0, from, to);
        delete(&mut w, direction, "char");
        assert_eq!(w.body(), "a  c\n", "{from}..{to} {direction}");
    }
    let mut w = W::new("x [**w**](https://a.example) y\n");
    w.select(0, 6, 6);
    delete(&mut w, "backward", "char");
    assert_eq!(w.body(), "x  y\n");
    // A word deletion takes the whole bold word with its signs.
    let mut w = W::new("one **two** three\n");
    w.select(0, 11, 11);
    delete(&mut w, "backward", "word");
    assert_eq!(w.body(), "one  three\n");
}

#[test]
fn at_l1_14_f_a_deletion_over_a_sign_never_leaves_half_a_pair() {
    let mut w = W::new("**ab** cd\n");
    w.select(0, 3, 8);
    delete(&mut w, "backward", "char");
    assert_eq!(w.body(), "**a**d\n");
    // Signs alone hold nothing to delete.
    let mut w = W::new("**ab**\n");
    w.select(0, 0, 2);
    delete(&mut w, "forward", "char");
    assert_eq!(w.body(), "**ab**\n");
    // Typing over a selection that cuts a pair, a paste included.
    let mut w = W::new("**ab** cd\n");
    w.select(0, 3, 8);
    w.ok("text.insert", json!({ "text": "Z" }));
    assert_eq!(look(&mut w, 0).0, "aZd");
}

#[test]
fn a_block_that_starts_or_ends_with_a_format_is_joined_and_split_without_signs() {
    let mut w = W::new("**a**\n\n**b**\n");
    // The start of the second block is inside its bold.
    w.select(1, 2, 2);
    delete(&mut w, "backward", "char");
    assert_eq!(w.body(), "**ab**\n");
    let mut w = W::new("**a**\n\n**b**\n");
    w.select(0, 3, 3);
    delete(&mut w, "forward", "char");
    assert_eq!(w.body(), "**ab**\n");
    let mut w = W::new("**abcd**\n");
    w.select(0, 4, 4);
    w.ok("text.splitBlock", json!({}));
    assert_eq!(w.body(), "**ab**\n\n**cd**\n");
    let mut w = W::new("**ab**\n");
    w.select(0, 4, 4);
    w.ok("text.splitBlock", json!({}));
    assert_eq!((w.text(0), w.text(1)), ("**ab**".to_string(), String::new()));
}

#[test]
fn at_l1_14_g_closing_signs_apply_the_format_and_undo_gives_the_typed_characters() {
    for (typed, formatted, seen) in [
        ("**word**", "**word**", "word"),
        ("*word*", "*word*", "word"),
        ("~~word~~", "~~word~~", "word"),
        ("`word`", "`word`", "word"),
        ("[text](https://a.example)", "[text](https://a.example)", "text"),
    ] {
        let mut w = W::new("&nbsp;\n");
        w.select(0, 0, 0);
        keys(&mut w, typed);
        assert_eq!(w.body(), format!("{formatted}\n"), "{typed}");
        assert_eq!(look(&mut w, 0), (seen.to_string(), true), "{typed}");
        w.ok("edit.undo", json!({}));
        assert_eq!(look(&mut w, 0), (typed.to_string(), false), "{typed} undone");
        // Read again from the file, it is still plain.
        let project = w.ws.parent().unwrap().to_path_buf();
        w.s.run("workspace.open", &path_param(&project), &Actor::app()).unwrap();
        assert_eq!(look(&mut w, 0), (typed.to_string(), false), "{typed} read again");
    }
}

#[test]
fn what_is_typed_is_what_is_shown_and_not_in_code() {
    for typed in ["2 * 3 * 4", "a_b_ c", "**", "* [a] <b> &nbsp; ~x~", "[a](javascript:x)", "![a](u)", "``", "a ` b"] {
        let mut w = W::new("x\n");
        w.select(0, 1, 1);
        keys(&mut w, typed);
        assert_eq!(look(&mut w, 0), (format!("x{typed}"), false), "{typed} in {:?}", w.body());
    }
    let mut w = W::new("```\nx\n```\n");
    w.select(0, 1, 1);
    keys(&mut w, "**a**");
    assert_eq!(w.text(0), "x**a**");
    // Text put in at once, a paste or a program's, is Markdown as before.
    let mut w = W::new("**b**\n");
    w.select(0, 5, 5);
    w.ok("text.insert", json!({ "text": "x *y*" }));
    assert_eq!(w.body(), "**b**x *y*\n");
}

#[test]
fn typing_at_the_edge_of_a_format_goes_on_with_it() {
    let mut w = W::new("`c`\n");
    w.select(0, 2, 2);
    keys(&mut w, "x");
    assert_eq!(w.body(), "`c`x\n");
    let mut w = W::new("**b**\n");
    w.select(0, 5, 5);
    keys(&mut w, " and c");
    assert_eq!(w.body(), "**b and c**\n");
    // After the signs that closed a format, what is typed next is outside it.
    let mut w = W::new("&nbsp;\n");
    w.select(0, 0, 0);
    keys(&mut w, "**a** b");
    assert_eq!(w.body(), "**a** b\n");
    // Mod+B at the end of bold text turns it off for what is typed.
    let mut w = W::new("**b**\n");
    w.select(0, 3, 3);
    w.mark("bold");
    keys(&mut w, "xy");
    assert_eq!(w.body(), "**b**xy\n");
}
