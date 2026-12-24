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
    assert_eq!((e.code, e.details["reason"].as_str()), (ErrorCode::InvalidParams, Some("at_edge")));
    let e = w.err("block.move", json!({ "block": last, "delta": 1 }));
    assert_eq!(e.details["reason"].as_str(), Some("at_edge"));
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
        assert_eq!((e.code, e.details["reason"].as_str()), (ErrorCode::InvalidParams, Some("into_itself")), "{key} {target}: {e}");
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
        assert_eq!(w.err("block.move", params).code, ErrorCode::InvalidParams);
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

/// What each block says, whatever its place.
fn said(w: &mut W) -> Vec<String> {
    let mut all: Vec<String> =
        w.blocks().iter().map(|b| format!("{}:{}", b["type"].as_str().unwrap_or(""), b["markdown"].as_str().unwrap_or(""))).collect();
    all.sort();
    all
}

#[test]
fn moving_any_block_of_a_mixed_page_either_way_loses_nothing_and_undoes() {
    let body = "# Title\n\ntext\n\n- a\n  - b\n\n  more\n- [ ] c\n\n1. one\n2. two\n\n```sh\nls\n```\n\n    indented\n\n---\n\n> q\n>\n> - x\n> - y\n\n> [!NOTE]\n> n\n>\n> tail\n\n<details>\n<summary>t</summary>\n\ninner\n\n</details>\n\n<div>raw</div>\n\n[ref]: https://example.org\n";
    for body in [body.to_string(), body.replace('\n', "\r\n"), body.trim_end().to_string()] {
        let mut w = W::new(&body);
        let count = w.blocks().len();
        let before = said(&mut w);
        let mut moved = 0;
        for n in 0..count {
            for delta in [-1, 1] {
                let id = w.id(n);
                match w.run("block.move", json!({ "block": id, "delta": delta })) {
                    Ok(_) => {
                        assert_eq!(said(&mut w), before, "block {n} by {delta}: {:?}", w.body());
                        w.ok("edit.undo", json!({}));
                        moved += 1;
                    }
                    Err(e) => assert_eq!(e.code, ErrorCode::InvalidParams, "block {n} by {delta}: {e}"),
                }
                assert_eq!(w.body(), body, "block {n} by {delta}");
            }
        }
        assert!(moved > count, "{moved} moves of {count} blocks");
    }
}
