//! Acceptance tests of US-L1-08, engine half: `block.move` (AT-L1-08-a to -c). Every check reads
//! the file back.

use notecraft_engine::ErrorCode;
use serde_json::{Value, json};

use crate::containers::W;

/// Moves block `n` with `extra`, the other ids named by position (`"#2"`).
fn move_in(w: &mut W, n: usize, mut extra: Value) {
    let ids: Vec<Value> = w.blocks().iter().map(|b| b["block"].clone()).collect();
    for key in ["after", "parent"] {
        if let Some(at) = extra[key].as_str().and_then(|s| s.strip_prefix('#')).and_then(|s| s.parse::<usize>().ok()) {
            extra[key] = ids[at].clone();
        }
    }
    extra["block"] = ids[n].clone();
    w.ok("block.move", extra);
}

/// Body before, the block moved, how, and the body after.
fn check(body: &str, n: usize, how: Value, after: &str) {
    let mut w = W::new(body);
    move_in(&mut w, n, how.clone());
    assert_eq!(w.body(), after, "block {n} of {body:?} moved {how}");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.body(), body, "one undo restores it");
}

#[test]
fn at_l1_08_a_a_block_moves_up_down_and_after_another_and_one_undo_restores_it() {
    let body = "one\n\ntwo\n\nthree\n";
    check(body, 1, json!({ "delta": -1 }), "two\n\none\n\nthree\n");
    check(body, 1, json!({ "delta": 1 }), "one\n\nthree\n\ntwo\n");
    check(body, 0, json!({ "after": "#2" }), "two\n\nthree\n\none\n");
    check(body, 2, json!({ "after": null }), "three\n\none\n\ntwo\n");
}

#[test]
fn at_l1_08_a_the_block_keeps_its_id_and_the_bytes_of_the_others_stay() {
    let body = "#   odd   heading  ##\n\n*   star\n*   other\n\n___\n\nlast\n";
    let mut w = W::new(body);
    let ids: Vec<String> = (0..5).map(|n| w.id(n)).collect();
    move_in(&mut w, 4, json!({ "delta": -1 }));
    assert_eq!(w.body(), "#   odd   heading  ##\n\n*   star\n*   other\n\nlast\n\n___\n");
    assert_eq!(w.id(3), ids[4]);
    assert_eq!(w.id(4), ids[3]);
}

#[test]
fn at_l1_08_a_list_items_are_renumbered_and_crlf_and_a_missing_final_newline_hold() {
    check("1. a\n2. b\n3. c\n", 2, json!({ "delta": -1 }), "1. a\n2. c\n3. b\n");
    check("one\r\n\r\ntwo\r\n", 1, json!({ "delta": -1 }), "two\r\n\r\none\r\n");
    let mut w = W::new("one\n\ntwo");
    move_in(&mut w, 1, json!({ "delta": -1 }));
    assert_eq!(w.body(), "two\n\none\n");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.body(), "one\n\ntwo");
}

#[test]
fn at_l1_08_b_children_move_with_every_kind_of_parent() {
    check("- a\n  - a1\n    - a2\n- b\n", 3, json!({ "delta": -1 }), "- b\n- a\n  - a1\n    - a2\n");
    check("x\n\n> q\n>\n> inside\n", 1, json!({ "delta": -1 }), "> q\n>\n> inside\n\nx\n");
    check("> [!TIP]\n> 🎬 q\n>\n> - in\n\ny\n", 0, json!({ "delta": 1 }), "y\n\n> [!TIP]\n> 🎬 q\n>\n> - in\n");
    check(
        "<details>\n<summary>t</summary>\n\nhidden\n\n</details>\n\ny\n",
        0,
        json!({ "delta": 1 }),
        "y\n\n<details>\n<summary>t</summary>\n\nhidden\n\n</details>\n",
    );
}

#[test]
fn at_l1_08_b_blocks_cross_containers_and_take_their_children_along() {
    // Into a quote, as its last and as its first child.
    check("> q\n\n- a\n  - b\n", 1, json!({ "parent": "#0" }), "> q\n>\n> - a\n>   - b\n");
    check("> q\n>\n> old\n\nnew\n", 2, json!({ "parent": "#0", "after": null }), "> q\n>\n> new\n>\n> old\n");
    // Out of a quote.
    check("> q\n>\n> inside\n\ny\n", 1, json!({ "after": "#2" }), "> q\n\ny\n\ninside\n");
    // Under a list item and out again.
    check("- a\n\npara\n", 1, json!({ "parent": "#0" }), "- a\n\n  para\n");
    check("- a\n  - b\n  - c\n- d\n", 1, json!({ "after": "#3" }), "- a\n  - c\n- d\n- b\n");
    // Between the items of a list, and into an item of another container.
    let mut w = W::new("- a\n- b\n\n> q\n>\n> - z\n");
    move_in(&mut w, 0, json!({ "after": "#3" }));
    assert_eq!(w.shape(), ["bulleted:0:b", "quote:0:q", "bulleted:1:z", "bulleted:1:a"]);
}

#[test]
fn at_l1_08_b_the_first_and_last_places_of_a_container_are_its_edges() {
    let mut w = W::new("> q\n>\n> one\n>\n> two\n\nafter\n");
    let (first, last) = (w.id(1), w.id(2));
    let e = w.err("block.move", json!({ "block": first, "delta": -1 }));
    assert_eq!((e.code, e.details["reason"].as_str()), (ErrorCode::InvalidParams, Some("atEdge")));
    let e = w.err("block.move", json!({ "block": last, "delta": 1 }));
    assert_eq!(e.details["reason"].as_str(), Some("atEdge"));
    let top = w.id(0);
    w.err("block.move", json!({ "block": top, "delta": -1 }));
}

#[test]
fn at_l1_08_c_a_block_is_never_moved_into_itself_or_what_it_holds() {
    let body = "- a\n  - b\n    - c\n\n> q\n>\n> in\n";
    let mut w = W::new(body);
    let ids: Vec<String> = (0..5).map(|n| w.id(n)).collect();
    for (block, key, target) in [(0, "parent", 0), (0, "parent", 1), (0, "parent", 2), (0, "after", 0), (0, "after", 2), (3, "parent", 4)] {
        let mut params = json!({ "block": ids[block] });
        params[key] = json!(ids[target]);
        let e = w.err("block.move", params);
        assert_eq!((e.code, e.details["reason"].as_str()), (ErrorCode::InvalidParams, Some("intoItself")), "{key} {target}: {e}");
    }
}

#[test]
fn a_move_to_where_the_block_is_writes_nothing() {
    let start = "- a\n  - b\n\n\n\none\n";
    let body = "one\n\n- a\n  - b\n";
    let mut w = W::new(start);
    let last = w.id(2);
    w.ok("block.move", json!({ "block": last, "after": null }));
    assert_eq!(w.body(), body);
    let ids: Vec<String> = (0..3).map(|n| w.id(n)).collect();
    let rev = w.ok("page.get", json!({ "format": "blocks" }))["rev"].clone();
    for params in [
        json!({ "block": ids[0], "after": null }),
        json!({ "block": ids[1], "after": ids[0] }),
        json!({ "block": ids[2], "parent": ids[1] }),
        json!({ "block": ids[2], "parent": ids[1], "after": null }),
    ] {
        let done = w.ok("block.move", params.clone());
        assert_eq!(done["rev"], rev, "{params}");
        assert_eq!(w.body(), body, "{params}");
    }
    // None of them is a step of its own: one undo takes the real move back.
    w.ok("edit.undo", json!({}));
    assert_eq!(w.body(), start);
}

#[test]
fn a_move_that_cannot_be_written_or_is_badly_asked_for_writes_nothing() {
    let mut w = W::new("- a\n\n## head\n\ntext\n");
    let ids: Vec<String> = (0..3).map(|n| w.id(n)).collect();
    // A list item holds no heading; a paragraph holds nothing.
    for params in [json!({ "block": ids[1], "parent": ids[0] }), json!({ "block": ids[0], "parent": ids[2] })] {
        let e = w.err("block.move", params);
        assert_eq!(e.details["reason"].as_str(), Some("notHeld"), "{e}");
    }
    for params in [
        json!({ "block": ids[0] }),
        json!({ "block": ids[0], "delta": 0 }),
        json!({ "block": ids[0], "delta": 2 }),
        json!({ "block": ids[0], "delta": 1, "after": ids[2] }),
        json!({ "block": ids[1], "parent": ids[0], "after": ids[2] }),
    ] {
        assert_eq!(w.err("block.move", params).code, ErrorCode::InvalidParams);
    }
    let e = w.err("block.move", json!({ "block": "00000000000000000000000000", "delta": 1 }));
    assert_eq!(e.code, ErrorCode::NotFound);
    let e = w.err("block.move", json!({ "block": ids[0], "delta": 1, "expectedRev": "nope" }));
    assert_eq!(e.code, ErrorCode::Conflict);
}

/// The position after block `n` of `shape` and what is under it.
fn end_of(shape: &[(usize, String)], n: usize) -> usize {
    n + 1 + shape[n + 1..].iter().take_while(|b| b.0 > shape[n].0).count()
}

fn shaped(w: &mut W) -> Vec<(usize, String)> {
    w.shape()
        .iter()
        .map(|s| {
            let mut parts = s.splitn(3, ':');
            let (kind, depth, text) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
            (depth.parse().unwrap(), format!("{kind}:{text}"))
        })
        .collect()
}

/// The lines that say something, as they stand in the file, sorted. A number of a list counts as
/// any number: lists are renumbered.
fn lines(body: &str) -> Vec<String> {
    let mut all: Vec<String> = body
        .lines()
        .filter(|l| !l.trim_start_matches(['>', ' ']).is_empty())
        .map(|l| match l.split_once(". ") {
            Some((n, rest)) if n.parse::<u32>().is_ok() => format!("#. {rest}"),
            _ => l.to_string(),
        })
        .collect();
    all.sort();
    all
}

const MIXED: &str = "# Title\n\ntext\n\n- a\n  - b\n\n  more\n- [ ] c\n\n1. one\n2. two\n\n```sh\nls\n```\n\n    indented\n\n---\n\n> q\n>\n> - x\n> - y\n\n> [!NOTE]\n> n\n>\n> tail\n\n<details>\n<summary>t</summary>\n\ninner\n\n</details>\n\n<div>raw</div>\n\n[ref]: https://example.org\n";

#[test]
fn moving_any_block_one_place_puts_it_there_and_changes_no_line() {
    for body in [MIXED.to_string(), MIXED.replace('\n', "\r\n"), MIXED.trim_end().to_string()] {
        let mut w = W::new(&body);
        let before = shaped(&mut w);
        let mut moved = 0;
        // The moves after which the indented code is written fenced.
        let mut fenced = Vec::new();
        for n in 0..before.len() {
            for delta in [-1, 1] {
                let depth = before[n].0;
                let end = end_of(&before, n);
                let other = if delta < 0 {
                    (0..n).rev().take_while(|i| before[*i].0 >= depth).find(|i| before[*i].0 == depth)
                } else {
                    Some(end).filter(|e| *e < before.len() && before[*e].0 == depth)
                };
                let id = w.id(n);
                match w.run("block.move", json!({ "block": id, "delta": delta })) {
                    Ok(_) => {
                        let o = other.expect("a move past the edge is refused");
                        let mut want = before.clone();
                        if delta < 0 {
                            want[o..end].rotate_left(n - o);
                        } else {
                            want[n..end_of(&before, o)].rotate_left(end - n);
                        }
                        assert_eq!(shaped(&mut w), want, "block {n} by {delta}");
                        let now = w.body();
                        let mut was = lines(&body);
                        if !now.contains("    indented") {
                            fenced.push((n, delta));
                            was.retain(|l| l != "    indented");
                            was.extend(["```", "```", "indented"].map(str::to_string));
                            was.sort();
                        }
                        assert_eq!(lines(&now), was, "block {n} by {delta}: {now:?}");
                        w.ok("edit.undo", json!({}));
                        moved += 1;
                    }
                    Err(e) => assert_eq!(e.code, ErrorCode::InvalidParams, "block {n} by {delta}: {e}"),
                }
                assert_eq!(w.body(), body, "block {n} by {delta}");
            }
        }
        assert!(moved > before.len(), "{moved} moves of {} blocks", before.len());
        // Only where the indented code ends up right after the list: the item "two" moved past the
        // code that parted them, that code moved away either way, or the indented code moved up.
        assert_eq!(fenced, [(7, 1), (8, -1), (8, 1), (9, -1)], "{body:?}");
    }
}

#[test]
fn moving_any_block_after_any_other_puts_it_there_with_what_it_holds() {
    let mut w = W::new(MIXED);
    let before = shaped(&mut w);
    let mut moved = 0;
    for n in 0..before.len() {
        let end = end_of(&before, n);
        for t in 0..before.len() {
            let (block, after) = (w.id(n), w.id(t));
            match w.run("block.move", json!({ "block": block, "after": after })) {
                Ok(_) => {
                    let mut want = before.clone();
                    let mut held: Vec<_> = want.drain(n..end).collect();
                    let at = end_of(&want, if t < n { t } else { t - (end - n) });
                    let by = before[t].0 as isize - before[n].0 as isize;
                    for b in &mut held {
                        b.0 = (b.0 as isize + by) as usize;
                    }
                    want.splice(at..at, held);
                    assert_eq!(shaped(&mut w), want, "block {n} after {t}: {:?}", w.body());
                    if w.body() != MIXED {
                        w.ok("edit.undo", json!({}));
                        moved += 1;
                    }
                }
                Err(e) => assert_eq!(e.code, ErrorCode::InvalidParams, "block {n} after {t}: {e}"),
            }
            assert_eq!(w.body(), MIXED, "block {n} after {t}");
        }
    }
    assert!(moved > 5 * before.len(), "{moved} moves of {} blocks", before.len());
}

#[test]
fn at_l1_08_e_indented_code_moved_right_after_a_list_stays_code_written_fenced() {
    check("    code\n\n- a\n", 0, json!({ "after": "#1" }), "- a\n\n```\ncode\n```\n");
    check("    code\n\np1\n\np2\n\np3\n\np4\n\n- a\n", 0, json!({ "after": "#5" }), "p1\n\np2\n\np3\n\np4\n\n- a\n\n```\ncode\n```\n");
    // Only what would read differently is rewritten.
    check("    code\n\n  para\n\n- a\n", 0, json!({ "after": "#2" }), "  para\n\n- a\n\n```\ncode\n```\n");
    // Where it still reads the same, it keeps its form.
    check("    code\n\ntext\n", 0, json!({ "delta": 1 }), "text\n\n    code\n");
}

#[test]
fn at_l1_08_e_a_list_moved_right_before_indented_code_fences_that_code_near_or_far() {
    check("- a\n\ntext\n\n    code\n", 1, json!({ "delta": -1 }), "text\n\n- a\n\n```\ncode\n```\n");
    check("    code\n\n- a\n", 1, json!({ "delta": -1 }), "- a\n\n```\ncode\n```\n");
    let far = "- a\n\ntext\n\np1\n\np2\n\np3\n\np4\n\np5\n\n    far\n";
    check(far, 1, json!({ "after": "#6" }), "- a\n\np1\n\np2\n\np3\n\np4\n\np5\n\ntext\n\n    far\n");
    check(far, 0, json!({ "after": "#6" }), "text\n\np1\n\np2\n\np3\n\np4\n\np5\n\n- a\n\n```\nfar\n```\n");
}

#[test]
fn a_neighbour_that_would_read_differently_takes_its_normal_form() {
    check("- a\n\ntext\n\n  para\n", 1, json!({ "delta": -1 }), "text\n\n- a\n\npara\n");
}

#[test]
fn a_move_is_refused_and_names_the_neighbour_that_has_no_other_form() {
    // A list kept as written would join the list it comes to follow.
    let body = "- ## h\n\ntext\n\n- a\n";
    let mut w = W::new(body);
    let text = w.id(1);
    let e = w.err("block.move", json!({ "block": text, "delta": -1 }));
    assert_eq!((e.code, e.details["reason"].as_str()), (ErrorCode::InvalidParams, Some("unrepresentable")), "{e}");
    // Named by type and id: the message is not marked as page text.
    let named = e.details["block"].as_str().expect("the neighbour's id");
    assert!(w.blocks().iter().any(|b| b["block"] == named && b["block"] != text.as_str()), "{e}");
    assert!(e.message.contains(named), "{e}");
    assert!(!e.message.contains("## h") && !e.message.contains("\"a\""), "{e}");
}

#[test]
fn ids_stay_when_two_definitions_become_neighbours() {
    let mut w = W::new("intro\n\n[a]: https://a.example\n\nmiddle\n\n[b]: https://b.example\n");
    let (intro, middle) = (w.id(0), w.id(2));
    w.ok("block.move", json!({ "block": middle, "delta": -1 }));
    assert_eq!((w.id(0), w.id(1)), (intro, middle.clone()), "{:?}", w.body());
    w.ok("block.move", json!({ "block": middle, "delta": -1 }));
    assert_eq!(w.id(0), middle);
}

#[test]
fn a_move_adds_no_placeholder_text_to_a_quote_or_callout() {
    let body = "> [!TIP]\n> - one\n>\n> para\n";
    let mut w = W::new(body);
    for (n, delta) in [(2, -1), (1, 1)] {
        let id = w.id(n);
        let e = w.err("block.move", json!({ "block": id, "delta": delta }));
        assert_eq!(e.details["reason"].as_str(), Some("unrepresentable"), "{e}");
    }
    // Moving it out, or a list item within, stays possible.
    check(body, 2, json!({ "after": "#0" }), "> [!TIP]\n> - one\n\npara\n");
}

#[test]
fn quote_lines_that_did_not_move_keep_their_marks() {
    check("> t\n>\n>b\n>\n> c\n", 1, json!({ "delta": 1 }), "> t\n>\n> c\n>\n>b\n");
}

#[test]
fn a_move_that_would_nest_too_deep_is_refused() {
    let mut body = String::new();
    for i in 0..32 {
        body.push_str(&format!("{}- {i}\n", "  ".repeat(i)));
    }
    body.push_str("- x\n");
    let mut w = W::new(&body);
    let (deepest, x) = (w.id(31), w.id(32));
    let e = w.err("block.move", json!({ "block": x, "parent": deepest }));
    assert_eq!(e.details["reason"].as_str(), Some("tooDeep"), "{e}");
}

#[test]
fn at_l1_08_e_tab_indented_code_is_fenced_like_any_indented_code() {
    check("\tcode\n\n- a\n", 0, json!({ "after": "#1" }), "- a\n\n```\ncode\n```\n");
    check("- a\n\ntext\n\n\tone\n\t\ttwo\n", 1, json!({ "delta": -1 }), "text\n\n- a\n\n```\none\n\ttwo\n```\n");
    // Where it reads the same it stays as it is written.
    check("\tcode\n\ntext\n", 0, json!({ "delta": 1 }), "text\n\n\tcode\n");
}

#[test]
fn an_empty_list_item_moves_like_any_other() {
    for (body, n, how) in [("- a\n  - b\n  -\n", 2, json!({ "delta": -1 })), ("- a\n-\n", 1, json!({ "parent": "#0" }))] {
        let mut w = W::new(body);
        let mut want = w.shape();
        move_in(&mut w, n, how.clone());
        if how["delta"].is_null() {
            want[1] = "bulleted:1:".to_string();
        } else {
            want.swap(1, 2);
        }
        assert_eq!(w.shape(), want, "{body:?}: {:?}", w.body());
        w.ok("edit.undo", json!({}));
        assert_eq!(w.body(), body);
    }
}

#[test]
fn a_paragraph_moves_into_an_empty_quote_or_callout_as_tab_puts_it_there() {
    for body in [">\n\npara\n", "> [!NOTE]\n\npara\n"] {
        let mut tab = W::new(body);
        let para = tab.id(1);
        tab.ok("block.indent", json!({ "block": para }));
        let mut w = W::new(body);
        move_in(&mut w, 1, json!({ "parent": "#0" }));
        assert_eq!(w.body(), tab.body(), "{body:?}");
    }
}
