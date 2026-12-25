//! Acceptance tests of US-L1-03, engine half: paragraphs and headings through `page.get`,
//! `block.*`, `select.set` and `text.*` (AT-L1-03-a to -e). The editor comes with phase B. Every
//! check reads the file back.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use notecraft_engine::{Actor, CmdError, Session};
use notecraft_model::Clock;
use serde_json::{Value, json};

use crate::support::*;

/// A clock the test moves by hand.
#[derive(Clone)]
struct Hand(Arc<AtomicU64>);

impl Clock for Hand {
    fn now_ms(&mut self) -> Option<u64> {
        Some(self.0.load(Ordering::SeqCst))
    }
}

struct W {
    _dir: TempDir,
    ws: PathBuf,
    s: Session,
    now: Arc<AtomicU64>,
    page: String,
    path: String,
}

impl W {
    /// A workspace with one page whose body is `body`.
    fn new(body: &str) -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        let now = Arc::new(AtomicU64::new(1_000_000));
        s.set_clock(Box::new(Hand(Arc::clone(&now))));
        let r = s.run("page.create", &json!({ "title": "T", "markdown": body }), &Actor::app()).unwrap();
        let (page, path) = (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string());
        W { _dir: dir, ws, s, now, page, path }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &Actor::app()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        self.s.run(id, &params, &Actor::app()).expect_err("the command should fail")
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.ws.join(&self.path)).unwrap()
    }

    fn blocks(&mut self) -> Vec<Value> {
        let r = self.ok("page.get", json!({ "page": self.page, "format": "blocks" }));
        r["blocks"].as_array().unwrap().clone()
    }

    fn block(&mut self, n: usize) -> String {
        self.blocks()[n]["block"].as_str().unwrap().to_string()
    }

    fn text_of(&mut self, n: usize) -> String {
        self.blocks()[n]["markdown"].as_str().unwrap().to_string()
    }

    fn select(&mut self, block: &str, from: u64, to: u64) {
        self.ok("select.set", json!({ "page": self.page, "block": block, "from": from, "to": to }));
    }

    fn type_text(&mut self, text: &str) -> Value {
        self.ok("text.insert", json!({ "text": text }))
    }

    fn undo(&mut self) {
        self.ok("edit.undo", json!({}));
    }

    fn wait(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}

const BODY: &str = "Intro\n\n\n\nDraft\n\n<div>raw</div>\n\nTail\n";

// ---- page.get ----

#[test]
fn page_get_returns_the_markdown_and_the_blocks_with_raw_blocks_verbatim() {
    let mut w = W::new("# Head\n\nText\n\n<div>raw</div>\n\n#### Four\n");
    let md = w.ok("page.get", json!({ "page": w.page }));
    assert_eq!(md["markdown"].as_str().unwrap().trim(), "# Head\n\nText\n\n<div>raw</div>\n\n#### Four");
    for key in ["page", "title", "parent", "order", "icon", "created", "trashed", "path", "rev"] {
        assert!(md.get(key).is_some(), "page.get lacks {key}");
    }
    let blocks = w.blocks();
    let shape: Vec<(String, Option<u64>, String)> =
        blocks.iter().map(|b| (b["type"].as_str().unwrap().into(), b["level"].as_u64(), b["markdown"].as_str().unwrap().into())).collect();
    assert_eq!(
        shape,
        vec![
            ("heading".into(), Some(1), "Head".into()),
            ("paragraph".into(), None, "Text".into()),
            ("raw".into(), None, "<div>raw</div>".into()),
            ("raw".into(), None, "#### Four".into()),
        ]
    );
    let ids: std::collections::BTreeSet<&str> = blocks.iter().map(|b| b["block"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 4);
    assert_eq!(
        w.ok("page.get", json!({ "page": w.page, "format": "blocks" }))["blocks"],
        Value::Array(blocks),
        "ids are stable while the session lives"
    );
}

#[test]
fn page_get_on_a_missing_page_is_not_found() {
    let mut w = W::new("x\n");
    assert_eq!(w.err("page.get", json!({ "page": "01JDX3Q5A0Z9V8K3F9AAAAAAAA" })).code.as_str(), "not_found");
}

/// A block inserted or deleted next to an indented code block leaves the code indented.
#[test]
fn inserting_and_deleting_around_indented_code_keeps_its_indentation() {
    let mut w = W::new("x\n\n    code\n");
    let x = w.block(0);
    let before = w.file();
    w.ok("block.insert", json!({ "page": w.page, "type": "paragraph", "after": x, "markdown": "new" }));
    assert_eq!(w.file(), before.replace("x\n\n", "x\n\nnew\n\n"));
    let new = w.block(1);
    w.ok("block.delete", json!({ "page": w.page, "block": new }));
    assert_eq!(w.file(), before);
    assert_eq!(w.blocks()[1]["markdown"], "code");
}

// ---- AT-L1-03-a ----

#[test]
fn at_l1_03_a_typing_and_turning_into_a_heading_changes_only_that_block() {
    let mut w = W::new(BODY);
    let before = w.file();
    let draft = w.block(1);
    w.select(&draft, 0, 5);
    w.type_text("Hello");
    w.ok("block.turnInto", json!({ "page": w.page, "block": draft, "type": "heading", "level": 2 }));
    assert_eq!(w.file(), before.replace("Draft", "## Hello"));
    assert_eq!(w.blocks()[1]["type"], "heading");
    assert_eq!(w.blocks()[1]["level"], 2);
}

#[test]
fn block_insert_setext_crlf_and_raw_blocks_survive_an_edit_of_another_block() {
    let body = "Title\r\n=====\r\n\r\nkeep  \r\n\r\n<div>\r\nraw\r\n</div>\r\n\r\nlast\r\n";
    let w = W::new("seed\n");
    // Replace the whole file by a hand-made CRLF one, as an external editor would.
    let full = w.file().replace('\n', "\r\n");
    let head: String = full.split("seed").next().unwrap().to_string();
    std::fs::write(w.ws.join(&w.path), format!("{head}{body}")).unwrap();
    let mut w2 = reopen(&w);
    let blocks = w2.blocks();
    assert_eq!(blocks[0]["type"], "heading");
    let last = blocks[3]["block"].as_str().unwrap().to_string();
    let before = w2.file();
    w2.ok("block.setText", json!({ "page": w2.page, "block": last, "markdown": "changed" }));
    assert_eq!(w2.file(), before.replace("last", "changed"));
    // A new block goes in with CRLF and leaves the others alone.
    let first = w2.block(1);
    let before = w2.file();
    w2.ok("block.insert", json!({ "page": w2.page, "type": "heading", "props": { "level": 3 }, "after": first, "markdown": "New" }));
    assert_eq!(w2.file(), before.replace("keep  \r\n\r\n", "keep  \r\n\r\n### New\r\n\r\n"));
}

/// A new session over the same files (what a reopen shows); ids are derived again.
fn reopen(w: &W) -> W {
    let project = w.ws.parent().unwrap().to_path_buf();
    let mut s = Session::new(registry());
    s.run("workspace.open", &path_param(&project), &Actor::app()).unwrap();
    W { _dir: TempDir::new(), ws: w.ws.clone(), s, now: Arc::clone(&w.now), page: w.page.clone(), path: w.path.clone() }
}

#[test]
fn setting_the_same_text_writes_nothing_and_records_no_step() {
    let mut w = W::new(BODY);
    let draft = w.block(1);
    let (before, steps) = (w.file(), w.s.history().len());
    w.ok("block.setText", json!({ "page": w.page, "block": draft, "markdown": "Draft" }));
    assert_eq!(w.file(), before);
    assert_eq!(w.s.history().len(), steps);
}

// ---- AT-L1-03-b ----

#[test]
fn at_l1_03_b_one_undo_restores_the_bytes_and_a_word_typed_in_pieces_is_one_step() {
    let mut w = W::new(BODY);
    let draft = w.block(1);
    let before = w.file();
    w.select(&draft, 5, 5);
    for piece in [" w", "o", "r", "d"] {
        w.type_text(piece);
    }
    assert_eq!(w.text_of(1), "Draft word");
    w.undo();
    assert_eq!(w.file(), before, "typing a word is one undo step");
    assert_eq!(w.text_of(1), "Draft");
}

#[test]
fn at_l1_03_b_a_caret_move_another_command_or_a_pause_starts_a_new_step() {
    let mut w = W::new(BODY);
    let draft = w.block(1);
    w.select(&draft, 5, 5);
    w.type_text("a");
    w.type_text("b");
    let after_ab = w.file();
    w.select(&draft, 6, 6); // a caret move
    w.type_text("c");
    w.undo();
    assert_eq!(w.file(), after_ab, "the caret move split the steps");
    w.undo();
    assert_eq!(w.text_of(1), "Draft");

    // Another command splits them.
    w.select(&draft, 5, 5);
    w.type_text("x");
    w.ok("block.turnInto", json!({ "page": w.page, "block": draft, "type": "heading", "level": 1 }));
    w.type_text("y");
    w.undo();
    assert_eq!(w.text_of(1), "Draftx");
    w.undo();
    assert_eq!(w.blocks()[1]["type"], "paragraph");
    w.undo();
    assert_eq!(w.text_of(1), "Draft");

    // A pause splits them.
    w.select(&draft, 5, 5);
    w.type_text("p");
    w.wait(5_000);
    w.type_text("q");
    w.undo();
    assert_eq!(w.text_of(1), "Draftp");
}

#[test]
fn at_l1_03_b_a_step_ends_at_a_word_boundary_after_twenty_characters() {
    let mut w = W::new("x\n");
    let b = w.block(0);
    w.select(&b, 1, 1);
    let typed = " word".repeat(8);
    for c in typed.chars() {
        w.type_text(&c.to_string());
    }
    let full = w.text_of(0);
    w.undo();
    let rest = w.text_of(0);
    assert!(rest.len() < full.len() && full.starts_with(&rest), "the last step is a part of the text");
    assert!(rest.len() > 20, "a step holds at least twenty characters");
    assert!(full[rest.len()..].starts_with(' '), "the next step starts at a word boundary");
    assert!(w.s.history().len() < typed.len(), "typing is coalesced");
}

// ---- AT-L1-03-c ----

#[test]
fn at_l1_03_c_backspace_at_the_start_of_a_heading_makes_a_paragraph() {
    let mut w = W::new("Before\n\n## Title\n");
    let h = w.block(1);
    w.select(&h, 0, 0);
    w.ok("text.delete", json!({ "direction": "backward" }));
    assert_eq!(w.blocks()[1]["type"], "paragraph");
    assert_eq!(w.text_of(1), "Title");
    assert!(w.file().contains("\n\nTitle\n") && !w.file().contains("## Title"));
    assert_eq!(w.blocks().len(), 2);
}

#[test]
fn backspace_at_the_start_of_a_paragraph_merges_into_the_previous_text_or_removes_an_empty_one() {
    let mut w = W::new("one\n\ntwo\n\n<div>raw</div>\n\nthree\n");
    let two = w.block(1);
    w.select(&two, 0, 0);
    w.ok("text.delete", json!({ "direction": "backward" }));
    assert_eq!(w.text_of(0), "onetwo");
    assert_eq!(w.blocks().len(), 3);
    // The caret sits at the join.
    w.type_text("-");
    assert_eq!(w.text_of(0), "one-two");
    // The previous block is raw: nothing merges, nothing is lost.
    let three = w.block(2);
    w.select(&three, 0, 0);
    let before = w.file();
    w.ok("text.delete", json!({ "direction": "backward" }));
    assert_eq!(w.file(), before);
    // An empty previous block is removed.
    let raw = w.block(1);
    w.ok("block.delete", json!({ "page": w.page, "block": raw }));
    let first = w.block(0);
    w.ok("block.setText", json!({ "page": w.page, "block": first, "markdown": "" }));
    let tail = w.block(1);
    w.select(&tail, 0, 0);
    w.ok("text.delete", json!({ "direction": "backward" }));
    assert_eq!(w.blocks().len(), 1);
    assert_eq!(w.text_of(0), "three");
}

#[test]
fn delete_at_the_end_merges_the_next_text_block() {
    let mut w = W::new("one\n\ntwo\n");
    let one = w.block(0);
    w.select(&one, 3, 3);
    w.ok("text.delete", json!({ "direction": "forward" }));
    assert_eq!(w.blocks().len(), 1);
    assert_eq!(w.text_of(0), "onetwo");
}

// ---- AT-L1-03-d ----

#[test]
fn at_l1_03_d_enter_in_the_middle_splits_the_block_at_the_caret() {
    let mut w = W::new("Before\n\nHelloWorld\n\nAfter\n");
    let b = w.block(1);
    w.select(&b, 5, 5);
    let r = w.ok("text.splitBlock", json!({}));
    let blocks = w.blocks();
    assert_eq!(blocks.len(), 4);
    assert_eq!((blocks[1]["markdown"].as_str(), blocks[2]["markdown"].as_str()), (Some("Hello"), Some("World")));
    assert_eq!(blocks[2]["block"], r["block"]);
    assert_eq!(w.file().matches("Hello\n\nWorld\n").count(), 1);
    // The caret moved to the start of the new block.
    w.type_text("x");
    assert_eq!(w.text_of(2), "xWorld");
}

#[test]
fn enter_after_a_heading_makes_a_paragraph_and_a_selection_is_deleted_first() {
    let mut w = W::new("## HeadTail\n");
    let h = w.block(0);
    w.select(&h, 2, 6);
    w.ok("text.splitBlock", json!({}));
    let blocks = w.blocks();
    assert_eq!((blocks[0]["type"].as_str(), blocks[0]["markdown"].as_str()), (Some("heading"), Some("He")));
    assert_eq!((blocks[1]["type"].as_str(), blocks[1]["markdown"].as_str()), (Some("paragraph"), Some("il")));
}

// ---- AT-L1-03-e ----

#[test]
fn at_l1_03_e_typing_hash_hash_space_makes_a_heading_two_and_undo_gives_the_characters_back() {
    let mut w = W::new("Above\n\n<div>raw</div>\n");
    let above = w.block(0);
    let p = w.ok("block.insert", json!({ "page": w.page, "type": "paragraph", "after": above }));
    let b = p["block"].as_str().unwrap().to_string();
    w.select(&b, 0, 0);
    w.type_text("#");
    w.type_text("#");
    w.type_text(" ");
    let blocks = w.blocks();
    assert_eq!((blocks[1]["type"].as_str(), blocks[1]["level"].as_u64(), blocks[1]["markdown"].as_str()), (Some("heading"), Some(2), Some("")));
    assert!(w.file().contains("\n\n##\n\n"));
    // The caret is in the empty heading: typing goes there.
    w.type_text("T");
    assert_eq!(w.text_of(1), "T");
    w.undo();
    w.undo();
    let blocks = w.blocks();
    assert_eq!(blocks[1]["type"], "paragraph");
    assert_eq!(blocks[1]["markdown"].as_str().unwrap(), "## ", "the typed characters are text again; only the file holds the escape");
    assert!(w.file().contains("\n\n\\## \n\n"), "{:?}", w.file());
    w.undo();
    assert_eq!(w.text_of(1), "", "the typing before the conversion was one step too");
}

// ---- errors ----

#[test]
fn turn_into_and_set_text_on_a_raw_block_are_invalid_params() {
    let mut w = W::new("a\n\n<div>raw</div>\n");
    let raw = w.block(1);
    let before = w.file();
    let e = w.err("block.turnInto", json!({ "page": w.page, "block": raw, "type": "heading", "level": 1 }));
    assert_eq!(e.code.as_str(), "invalid_params");
    assert_eq!(w.err("block.setText", json!({ "page": w.page, "block": raw, "markdown": "x" })).code.as_str(), "invalid_params");
    let a = w.block(0);
    assert_eq!(w.err("block.turnInto", json!({ "page": w.page, "block": a, "type": "list" })).code.as_str(), "invalid_params");
    assert_eq!(w.err("block.turnInto", json!({ "page": w.page, "block": a, "type": "heading", "level": 4 })).code.as_str(), "invalid_params");
    assert_eq!(w.file(), before);
}

#[test]
fn block_insert_refuses_other_types_and_nesting_and_says_why() {
    let mut w = W::new("a\n");
    let before = w.file();
    let e = w.err("block.insert", json!({ "page": w.page, "type": "image" }));
    assert_eq!(e.code.as_str(), "invalid_params");
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("unsupported"));
    assert!(e.message.contains("attachment.add"), "{}", e.message);
    assert!(w.err("block.insert", json!({ "page": w.page, "type": "view" })).message.contains("later"));
    let a = w.block(0);
    assert_eq!(w.err("block.insert", json!({ "page": w.page, "type": "paragraph", "parent": a })).code.as_str(), "invalid_params");
    assert_eq!(w.err("block.insert", json!({ "page": w.page, "type": "heading", "props": { "level": 5 } })).code.as_str(), "invalid_params");
    assert_eq!(w.file(), before);
}

#[test]
fn text_commands_without_a_caret_are_disabled_and_a_stale_caret_is_too() {
    let mut w = W::new("a\n\nb\n");
    for (id, p) in [("text.insert", json!({ "text": "x" })), ("text.delete", json!({ "direction": "backward" })), ("text.splitBlock", json!({}))] {
        assert_eq!(w.err(id, p.clone()).code.as_str(), "disabled", "{id}");
    }
    let (a, b) = (w.block(0), w.block(1));
    w.select(&a, 1, 1);
    w.ok("block.delete", json!({ "page": w.page, "block": a }));
    assert_eq!(w.err("text.insert", json!({ "text": "x" })).code.as_str(), "disabled", "the caret's block is gone");
    assert_eq!(w.blocks().len(), 1);
    let before = w.file();
    assert_eq!(w.err("select.set", json!({ "page": w.page, "block": b, "from": 9, "to": 9 })).code.as_str(), "invalid_params");
    assert_eq!(w.err("select.set", json!({ "page": w.page, "block": b, "from": 1, "to": 0 })).code.as_str(), "invalid_params");
    assert_eq!(w.file(), before);
}

#[test]
fn a_line_break_in_typed_text_is_refused_and_leaves_the_file_alone() {
    let mut w = W::new("a\n");
    let a = w.block(0);
    w.select(&a, 1, 1);
    let before = w.file();
    assert_eq!(w.err("text.insert", json!({ "text": "x\ny" })).code.as_str(), "invalid_params");
    assert_eq!(w.file(), before);
}

#[test]
fn select_set_is_not_an_undo_step() {
    let mut w = W::new("a\n");
    let a = w.block(0);
    let steps = w.s.history().len();
    w.select(&a, 0, 1);
    assert_eq!(w.s.history().len(), steps);
}

// ---- Unicode ----

#[test]
fn offsets_are_characters_and_a_delete_removes_one_grapheme_cluster_not_half_of_it() {
    let mut w = W::new("a\u{1F600}e\u{301}b\n");
    let b = w.block(0);
    // chars: a, emoji, e, combining acute, b
    w.select(&b, 4, 4);
    w.ok("text.delete", json!({ "direction": "backward" }));
    assert_eq!(w.text_of(0), "a\u{1F600}b", "e and its accent go together");
    w.select(&b, 2, 2);
    w.ok("text.delete", json!({ "direction": "backward" }));
    assert_eq!(w.text_of(0), "ab");
    w.select(&b, 0, 0);
    w.type_text("\u{1F600}");
    w.select(&b, 1, 1);
    w.ok("text.delete", json!({ "direction": "backward" }));
    assert_eq!(w.text_of(0), "ab");
    w.select(&b, 0, 1);
    w.type_text("\u{1F600}\u{1F600}");
    assert_eq!(w.text_of(0), "\u{1F600}\u{1F600}b");
    assert_eq!(w.err("select.set", json!({ "page": w.page, "block": b, "from": 4, "to": 4 })).code.as_str(), "invalid_params");
}

#[test]
fn deleting_by_word_removes_the_word_before_or_after_the_caret() {
    let mut w = W::new("one two  three\n");
    let b = w.block(0);
    w.select(&b, 8, 8);
    w.ok("text.delete", json!({ "direction": "backward", "unit": "word" }));
    assert_eq!(w.text_of(0), "one  three");
    w.select(&b, 4, 4);
    w.ok("text.delete", json!({ "direction": "forward", "unit": "word" }));
    assert_eq!(w.text_of(0), "one ");
}

// ---- block ids ----

#[test]
fn block_ids_survive_edits_and_undo_and_are_new_after_a_reload_that_drops_the_history() {
    let mut w = W::new("a\n\nb\n");
    let ids: Vec<String> = (0..2).map(|i| w.block(i)).collect();
    w.ok("block.setText", json!({ "page": w.page, "block": ids[0], "markdown": "z" }));
    assert_eq!((w.block(0), w.block(1)), (ids[0].clone(), ids[1].clone()));
    w.undo();
    assert_eq!((w.block(0), w.block(1)), (ids[0].clone(), ids[1].clone()));
    assert!(!std::fs::read_to_string(w.ws.join(&w.path)).unwrap().contains(&ids[0]), "ids are never written to the file");
    // An edit made outside: the ids are derived again and the old ones name nothing.
    let text = w.file().replace("a\n", "a\n\nextra\n");
    std::fs::write(w.ws.join(&w.path), text).unwrap();
    assert_eq!(w.blocks().len(), 3);
    assert_eq!(w.err("block.setText", json!({ "page": w.page, "block": ids[1], "markdown": "q" })).code.as_str(), "not_found");
}

// ---- review fixes (PR #42) ----

#[test]
fn text_insert_with_nothing_to_insert_and_a_collapsed_selection_changes_nothing() {
    let mut w = W::new("a\n");
    let a = w.block(0);
    w.select(&a, 1, 1);
    let (before, steps) = (w.file(), w.s.history().len());
    let r = w.type_text("");
    assert_eq!(r["changed"], false);
    assert_eq!(w.file(), before);
    assert_eq!(w.s.history().len(), steps, "no undo step");
}

#[test]
fn text_that_would_read_as_another_block_is_escaped_as_commonmark_and_a_leading_space_is_kept() {
    let mut w = W::new("a\n");
    let a = w.block(0);
    for (typed, written) in
        [("1. x", "1\\. x"), ("12) x", "12\\) x"), ("- x", "\\- x"), ("# x", "\\# x"), ("> x", "\\> x"), (" x", "&#32;x"), ("plain", "plain")]
    {
        w.ok("block.setText", json!({ "page": w.page, "block": a, "markdown": typed }));
        assert!(w.file().contains(&format!("\n{written}\n")), "{typed:?}: {:?}", w.file());
        assert_eq!(w.text_of(0), typed, "the model text has no escape");
    }
    // A leading space in a heading too.
    w.ok("block.insert", json!({ "page": w.page, "type": "heading", "props": { "level": 1 }, "markdown": " y" }));
    assert!(w.file().contains("# &#32;y"), "{:?}", w.file());
}

#[test]
fn every_refusal_of_a_text_has_its_own_reason() {
    let mut w = W::new("a\n");
    let a = w.block(0);
    let mut reason = |markdown: &str| {
        let e = w.err("block.setText", json!({ "page": w.page, "block": a, "markdown": markdown }));
        assert_eq!(e.code.as_str(), "invalid_params");
        (e.details.get("reason").and_then(Value::as_str).unwrap_or("").to_string(), e.message)
    };
    let (r1, m1) = reason("x\n\ny");
    let (r2, m2) = reason("a \"notecraft:view\" b");
    assert_eq!((r1.as_str(), r2.as_str()), ("blank_line", "reserved_form"));
    assert_ne!(m1, m2);
}

#[test]
fn without_a_caret_or_with_an_old_id_the_messages_say_what_to_do() {
    let mut w = W::new("a\n");
    let e = w.err("text.insert", json!({ "text": "x" }));
    assert!(e.message.contains("page.get") && e.message.contains("block.insert"), "{}", e.message);
    let e = w.err("block.setText", json!({ "page": w.page, "block": "01JDX3Q5A0Z9V8K3F9AAAAAAAA", "markdown": "q" }));
    assert_eq!(e.code.as_str(), "not_found");
    assert!(e.message.contains("page.get"), "{}", e.message);
}

/// One session over several calls, as the MCP server keeps it: select, type, split; the file is checked.
#[test]
fn one_session_select_then_type_then_split_writes_the_file_each_time() {
    let mut w = W::new("Hello\n");
    let b = w.block(0);
    w.select(&b, 5, 5);
    w.type_text(" world");
    assert!(w.file().contains("\nHello world\n"), "{:?}", w.file());
    w.select(&b, 5, 5);
    w.ok("text.splitBlock", json!({}));
    assert!(w.file().contains("\nHello\n\n&#32;world\n"), "{:?}", w.file());
    assert_eq!(w.blocks().len(), 2);
}

#[test]
fn moving_the_caret_to_another_block_and_back_to_the_same_offset_makes_two_undo_steps() {
    let mut w = W::new("one\n\ntwo\n");
    let (a, b) = (w.block(0), w.block(1));
    w.select(&a, 3, 3);
    w.type_text("x");
    w.select(&b, 0, 0);
    w.select(&a, 4, 4);
    w.type_text("y");
    assert_eq!(w.text_of(0), "onexy");
    w.undo();
    assert_eq!(w.text_of(0), "onex", "the second typing was its own step");
    w.undo();
    assert_eq!(w.text_of(0), "one");
}

#[test]
fn block_ids_of_a_version_the_table_forgot_are_not_found_with_a_clear_message() {
    let mut w = W::new("a\n");
    let a = w.block(0);
    let other = w.ok("page.create", json!({ "title": "O", "markdown": "o\n" }))["page"].as_str().unwrap().to_string();
    let ob = w.ok("page.get", json!({ "page": other, "format": "blocks" }))["blocks"][0]["block"].as_str().unwrap().to_string();
    // Many versions of another page push the first page's versions out of the table (512).
    for i in 0..520 {
        w.ok("block.setText", json!({ "page": other, "block": ob, "markdown": format!("v{i}") }));
    }
    let e = w.err("block.setText", json!({ "page": w.page, "block": a, "markdown": "c" }));
    assert_eq!(e.code.as_str(), "not_found");
    assert!(e.message.contains("page.get"), "{}", e.message);
    let fresh = w.block(0);
    w.ok("block.setText", json!({ "page": w.page, "block": fresh, "markdown": "c" }));
    w.undo();
    assert_eq!(w.text_of(0), "a", "undo still works after the table forgot the ids");
}

#[test]
fn offsets_are_those_of_the_typed_text_around_a_number_escape() {
    for typed in ["1. x", "12) x", "- x", " x"] {
        let n = typed.chars().count();
        for off in 0..=n {
            let chars: Vec<char> = typed.chars().collect();
            let mut w = W::new("a\n");
            let a = w.block(0);
            let set = |w: &mut W| w.ok("block.setText", json!({ "page": w.page, "block": a, "markdown": typed }));
            set(&mut w);
            let with = |from: usize, to: usize, mid: &str| -> String {
                chars.iter().take(from).collect::<String>() + mid + &chars.iter().skip(to).collect::<String>()
            };
            w.select(&a, off as u64, off as u64);
            w.type_text("Z");
            assert_eq!(w.text_of(0), with(off, off, "Z"), "{typed:?} insert at {off}");
            set(&mut w);
            if off > 0 {
                w.select(&a, off as u64, off as u64);
                w.ok("text.delete", json!({ "direction": "backward" }));
                assert_eq!(w.text_of(0), with(off - 1, off, ""), "{typed:?} backspace at {off}");
                set(&mut w);
            }
            if off < n {
                w.select(&a, off as u64, off as u64);
                w.ok("text.delete", json!({ "direction": "forward" }));
                assert_eq!(w.text_of(0), with(off, off + 1, ""), "{typed:?} delete at {off}");
                set(&mut w);
            }
            w.select(&a, off as u64, off as u64);
            w.ok("text.splitBlock", json!({}));
            let (l, r) = (w.text_of(0), w.text_of(1));
            assert_eq!((l, r), (with(off, n, ""), with(0, off, "")), "{typed:?} split at {off}");
        }
    }
}

#[test]
fn a_line_inside_a_paragraph_that_would_start_a_block_is_escaped_and_reads_back() {
    for text in ["a\n- b", "a\n# b", "a\n1. b", "a\n> b", "a\n+ b", "a\n```", "a\n===", "a\n---", "a\n 1) b", "1. a\n2. b"] {
        let mut w = W::new("seed\n");
        let a = w.block(0);
        w.ok("block.setText", json!({ "page": w.page, "block": a, "markdown": text }));
        assert_eq!(w.blocks().len(), 1, "{text:?} stays one block: {:?}", w.file());
        assert_eq!(w.text_of(0), text, "{text:?}");
        assert!(w.file().contains('\\') || w.file().contains("&#"), "{text:?} is escaped in the file: {:?}", w.file());
    }
}

#[test]
fn block_delete_removes_the_block_and_undo_brings_it_back() {
    let mut w = W::new("a\n\nb\n\nc\n");
    let b = w.block(1);
    let before = w.file();
    w.ok("block.delete", json!({ "page": w.page, "block": b }));
    assert_eq!(w.blocks().len(), 2);
    assert!(!w.file().contains("\nb\n"));
    w.undo();
    assert_eq!(w.file(), before);
}

#[test]
fn at_l1_03_f_an_empty_paragraph_and_a_text_that_looks_like_a_heading_come_back_as_they_were() {
    let mut w = W::new("one\n\ntwo\n");
    let one = w.block(0);
    w.ok("block.insert", json!({ "page": w.page, "type": "paragraph", "after": one }));
    let two = w.block(2);
    w.ok("block.insert", json!({ "page": w.page, "type": "paragraph", "after": two, "markdown": "## not a heading" }));
    let file = w.file();
    assert!(file.contains("\n&nbsp;\n"), "{file:?}");
    assert!(file.contains("\n\\## not a heading\n"), "{file:?}");
    let mut again = reopen(&w);
    let blocks = again.blocks();
    assert_eq!(blocks.len(), 4);
    assert_eq!((blocks[1]["type"].as_str(), blocks[1]["markdown"].as_str()), (Some("paragraph"), Some("")));
    assert_eq!((blocks[3]["type"].as_str(), blocks[3]["markdown"].as_str()), (Some("paragraph"), Some("## not a heading")));
}

#[test]
fn at_l1_03_g_a_space_typed_between_two_words_survives_a_re_read() {
    let mut w = W::new("\n");
    let b = w.ok("block.insert", json!({ "page": w.page, "type": "paragraph" }))["block"].as_str().unwrap().to_string();
    w.select(&b, 0, 0);
    w.type_text("Hello");
    let mut w = reopen(&w);
    let n = w.blocks().len() - 1;
    let b = w.block(n);
    w.select(&b, 5, 5);
    w.type_text(" ");
    let mut w = reopen(&w);
    let n = w.blocks().len() - 1;
    let b = w.block(n);
    w.select(&b, 6, 6);
    w.type_text("world");
    let mut w = reopen(&w);
    let n = w.blocks().len() - 1;
    assert_eq!(w.text_of(n), "Hello world");
}

#[test]
fn an_empty_heading_is_written_with_its_marks_only() {
    let mut w = W::new("a\n");
    w.ok("block.insert", json!({ "page": w.page, "type": "heading", "props": { "level": 2 } }));
    assert!(w.file().ends_with("\n\n##\n"), "{:?}", w.file());
    let blocks = w.blocks();
    assert_eq!((blocks[1]["type"].as_str(), blocks[1]["level"].as_u64(), blocks[1]["markdown"].as_str()), (Some("heading"), Some(2), Some("")));
}

#[test]
fn a_heading_without_a_level_is_invalid_params() {
    let mut w = W::new("a\n");
    let before = w.file();
    assert_eq!(w.err("block.insert", json!({ "page": w.page, "type": "heading" })).code.as_str(), "invalid_params");
    assert_eq!(w.file(), before);
}

#[test]
fn expected_rev_stale_is_a_conflict_that_writes_nothing_and_the_current_one_is_accepted() {
    let mut w = W::new("a\n");
    let rev = w.ok("page.get", json!({ "page": w.page }))["rev"].as_str().unwrap().to_string();
    let a = w.block(0);
    let before = w.file();
    let steps = w.s.history().len();
    let e = w.err("block.setText", json!({ "page": w.page, "block": a, "markdown": "b", "expectedRev": "stale" }));
    assert_eq!(e.code.as_str(), "conflict");
    assert_eq!(e.details.get("currentRev").and_then(Value::as_str), Some(rev.as_str()));
    assert_eq!(w.file(), before);
    assert_eq!(w.s.history().len(), steps);
    let r = w.ok("block.setText", json!({ "page": w.page, "block": a, "markdown": "b", "expectedRev": rev }));
    assert_ne!(r["rev"].as_str(), Some(rev.as_str()));
    assert_eq!(w.text_of(0), "b");
}

#[test]
fn every_block_command_takes_expected_rev() {
    let mut w = W::new("a\n");
    let a = w.block(0);
    let p = w.page.clone();
    for (id, params) in [
        ("block.insert", json!({ "page": p, "type": "paragraph" })),
        ("block.turnInto", json!({ "page": p, "block": a, "type": "heading", "level": 1 })),
        ("block.delete", json!({ "page": p, "block": a })),
    ] {
        let mut params = params;
        params["expectedRev"] = json!("stale");
        assert_eq!(w.err(id, params).code.as_str(), "conflict", "{id}");
    }
}

#[test]
fn text_that_looks_like_a_written_form_is_escaped_in_turn_and_round_trips() {
    for (typed, written) in [
        ("&nbsp;", "\\&nbsp;"),
        ("&#32;x", "\\&#32;x"),
        ("\\# x", "\\\\# x"),
        ("1\\. x", "1\\\\. x"),
        ("\\&nbsp;", "\\\\&nbsp;"),
        ("\\\\&nbsp;", "\\\\\\&nbsp;"),
    ] {
        let mut w = W::new("seed\n");
        let a = w.block(0);
        w.ok("block.setText", json!({ "page": w.page, "block": a, "markdown": typed }));
        assert!(w.file().contains(&format!("\n{written}\n")), "{typed:?}: {:?}", w.file());
        let mut again = reopen(&w);
        assert_eq!(again.text_of(0), typed);
    }
}

#[test]
fn a_long_run_of_backslashes_before_a_block_start_does_not_overflow_the_stack() {
    let typed = format!("{}# x", "\\".repeat(200_000));
    let mut w = W::new("seed\n");
    let a = w.block(0);
    w.ok("block.setText", json!({ "page": w.page, "block": a, "markdown": typed }));
    let mut again = reopen(&w);
    assert_eq!(again.text_of(0), typed);
}

/// An editor goes on typing after an undo: the step gives back the caret it was made from.
#[test]
fn undo_and_redo_give_back_the_caret_of_the_step() {
    let mut w = W::new("ab\n");
    let b = w.block(0);
    w.select(&b, 1, 1);
    w.ok("text.splitBlock", json!({}));
    w.undo();
    w.type_text("-");
    assert_eq!(w.text_of(0), "a-b", "typing goes where the split was made");
    w.undo();
    w.ok("edit.redo", json!({}));
    w.type_text("+");
    assert_eq!(w.text_of(0), "a-+b", "after a redo the caret is where the step left it");
}

#[test]
fn a_redone_word_gives_the_caret_back_after_the_whole_word() {
    let mut w = W::new("ab\n");
    let b = w.block(0);
    w.select(&b, 1, 1);
    w.type_text("x");
    w.type_text("y");
    w.undo();
    w.ok("edit.redo", json!({}));
    w.type_text("+");
    assert_eq!(w.text_of(0), "axy+b");
}
