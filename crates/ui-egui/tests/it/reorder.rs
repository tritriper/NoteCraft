//! US-L1-08 in the window: `Mod+Shift+Up/Down` and the drag handle (AT-L1-08-a to -c).
use egui::accesskit::Role;
use egui::{Key, Modifiers, Pos2, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};

use crate::editor::Page;
use crate::shell::press;

/// Ctrl+Shift: the test window says it runs on Linux on every machine.
const MOVE: Modifiers = Modifiers { command: true, shift: true, ..Modifiers::NONE };

fn said(p: &Page) -> String {
    p.h.state().status().to_owned()
}

/// The blocks as assistive technology hears them, top to bottom: text, focused, where.
fn seen(p: &Page) -> Vec<(String, bool, egui::Rect)> {
    let roles = [Role::Paragraph, Role::Heading, Role::Code, Role::ListItem];
    let mut out: Vec<_> = roles
        .into_iter()
        .flat_map(|role| p.h.query_all_by_role(role).collect::<Vec<_>>())
        .map(|n| (n.accesskit_node().value().unwrap_or_default(), n.is_focused(), n.rect()))
        .collect();
    out.sort_by(|a, b| a.2.min.y.total_cmp(&b.2.min.y));
    out
}

fn texts(p: &Page) -> Vec<String> {
    seen(p).into_iter().map(|b| b.0).collect()
}

fn focused(p: &Page) -> String {
    seen(p).into_iter().find(|b| b.1).map(|b| b.0).unwrap_or_default()
}

fn rect(p: &Page, text: &str) -> egui::Rect {
    let found = seen(p).into_iter().find(|b| b.0 == text);
    found.unwrap_or_else(|| panic!("no block {text:?}: {:?}", texts(p))).2
}

/// Clicks the block that says `text`.
fn click(p: &mut Page, text: &str) {
    let at = rect(p, text).center();
    p.click_at(at);
}

/// Shows the handle of the block that says `text` by pointing at it, and gives where it is.
fn handle(p: &mut Page, text: &str) -> Pos2 {
    p.h.hover_at(rect(p, text).center());
    p.h.run();
    p.h.get_by_label(&format!("Move block: {text}")).rect().center()
}

/// Drags the handle of `text` to `to`; `Escape` pressed on the way when `cancel`.
fn drag(p: &mut Page, text: &str, to: impl Fn(&Page, Pos2) -> Pos2, cancel: bool) {
    let from = handle(p, text);
    let to = to(p, from);
    p.h.drag_at(from);
    p.h.run();
    p.h.hover_at(from + vec2(0.0, 8.0));
    p.h.run();
    p.h.hover_at(to);
    p.h.run();
    if cancel {
        press(&mut p.h, Modifiers::NONE, Key::Escape);
    }
    p.h.drop_at(to);
    p.h.run();
    p.h.run();
}

/// Just above or below the middle of the block `text`, in the handle column, `levels` further in.
fn at(p: &Page, from: Pos2, text: &str, below: bool, levels: f32) -> Pos2 {
    let r = rect(p, text);
    let indent = 16.0;
    // The column of a handle of a block at depth 0, whatever the depth of `text`.
    pos2(from.x + levels * indent, r.center().y + if below { r.height() / 4.0 } else { -r.height() / 4.0 })
}

#[test]
fn at_l1_08_a_the_keys_move_the_focused_block_keep_the_caret_and_one_undo_restores_it() {
    let body = "one\n\ntwo\n\nthree\n";
    let mut p = Page::new("move-keys", body);
    p.click(1);
    p.key(Key::Home);
    p.key(Key::ArrowRight);
    press(&mut p.h, MOVE, Key::ArrowUp);
    assert_eq!(p.body(), "two\n\none\n\nthree\n");
    assert_eq!(focused(&p), "two");
    assert_eq!(said(&p), "Block moved up: place 1 of 3");
    p.type_text("^");
    assert_eq!(p.body(), "t^wo\n\none\n\nthree\n", "the caret keeps its offset");
    p.undo();
    p.undo();
    assert_eq!(p.body(), body);
    press(&mut p.h, MOVE, Key::ArrowDown);
    assert_eq!(p.body(), "one\n\nthree\n\ntwo\n");
    p.undo();
    assert_eq!(p.body(), body);
}

#[test]
fn at_the_edge_the_keys_write_nothing_and_say_so() {
    let mut p = Page::new("move-edge", "one\n\ntwo\n");
    p.click(0);
    press(&mut p.h, MOVE, Key::ArrowUp);
    assert!(said(&p).contains("already first"), "{}", said(&p));
    p.click(1);
    press(&mut p.h, MOVE, Key::ArrowDown);
    assert!(said(&p).contains("already last"), "{}", said(&p));
    assert_eq!(p.body(), "one\n\ntwo\n");
    assert_eq!(focused(&p), "two");
}

#[test]
fn at_l1_08_b_the_keys_move_a_block_with_its_children_and_a_closed_toggle_whole() {
    let mut p = Page::new("move-kids", "- a\n  - b\n- c\n");
    click(&mut p, "a");
    press(&mut p.h, MOVE, Key::ArrowDown);
    assert_eq!(p.body(), "- c\n- a\n  - b\n");
    let mut p = Page::new("move-shut", "<details>\n<summary>t</summary>\n\nhidden\n\n</details>\n\nafter\n");
    p.click(0);
    press(&mut p.h, Modifiers::COMMAND, Key::Enter);
    press(&mut p.h, MOVE, Key::ArrowDown);
    assert_eq!(p.body(), "after\n\n<details>\n<summary>t</summary>\n\nhidden\n\n</details>\n");
    assert_eq!(texts(&p), ["after", "t"], "it stays closed");
}

#[test]
fn at_l1_08_a_a_block_dragged_by_its_handle_goes_where_the_line_is_and_one_undo_restores_it() {
    let body = "one\n\ntwo\n\nthree\n";
    let mut p = Page::new("drag", body);
    drag(&mut p, "three", |p, from| at(p, from, "one", false, 0.0), false);
    assert_eq!(p.body(), "three\n\none\n\ntwo\n");
    assert!(said(&p).contains("moved"), "{}", said(&p));
    p.undo();
    assert_eq!(p.body(), body);
    drag(&mut p, "one", |p, from| at(p, from, "two", true, 0.0), false);
    assert_eq!(p.body(), "two\n\none\n\nthree\n");
}

#[test]
fn at_l1_08_b_a_drag_to_the_right_nests_and_takes_the_children_along() {
    let mut p = Page::new("drag-nest", "- a\n- b\n  - c\n");
    drag(&mut p, "b", |p, from| at(p, from, "a", true, 1.0), false);
    assert_eq!(p.body(), "- a\n  - b\n    - c\n");
    // And back out, by the handle column of the top level.
    drag(&mut p, "b", |p, from| pos2(from.x - 16.0, at(p, from, "a", true, 0.0).y), false);
    assert_eq!(p.body(), "- a\n- b\n  - c\n");
}

#[test]
fn at_l1_08_c_a_block_is_not_dragged_into_its_own_child() {
    let body = "- x\n- a\n  - b\n    - c\n- d\n";
    let mut p = Page::new("drag-own", body);
    // Over what it holds there is no place inside it: at the top level it stays where it is.
    drag(&mut p, "a", |p, from| at(p, from, "c", true, 0.0), false);
    assert_eq!(p.body(), body);
    assert!(said(&p).contains("stays"), "nothing was refused: {}", said(&p));
    // Further in, the place found is under the block before it, never under its own.
    drag(&mut p, "a", |p, from| at(p, from, "b", true, 3.0), false);
    assert_eq!(p.body(), "- x\n  - a\n    - b\n      - c\n- d\n");
}

#[test]
fn a_block_is_not_dropped_into_a_closed_toggle() {
    let mut p = Page::new("drag-shut", "<details>\n<summary>t</summary>\n\nhidden\n\n</details>\n\nx\n\ny\n");
    click(&mut p, "t");
    press(&mut p.h, Modifiers::COMMAND, Key::Enter);
    drag(&mut p, "y", |p, from| at(p, from, "t", true, 1.0), false);
    assert_eq!(p.body(), "<details>\n<summary>t</summary>\n\nhidden\n\n</details>\n\ny\n\nx\n");
    assert_eq!(texts(&p), ["t", "y", "x"], "it is in sight, after the toggle");
}

#[test]
fn a_drag_ended_by_a_change_from_outside_says_so() {
    let mut p = Page::new("drag-outside", "one\n\ntwo\n");
    let from = handle(&mut p, "two");
    p.h.drag_at(from);
    p.h.run();
    p.h.hover_at(from + vec2(0.0, -30.0));
    p.h.run();
    let text = std::fs::read_to_string(&p.file).unwrap().replace("one\n", "changed\n");
    std::fs::write(&p.file, &text).unwrap();
    p.h.state_mut().run_command("workspace.rescan", &serde_json::json!({})).unwrap();
    p.h.run();
    p.h.drop_at(from + vec2(0.0, -30.0));
    p.h.run();
    assert!(said(&p).contains("cancelled"), "{}", said(&p));
    assert_eq!(std::fs::read_to_string(&p.file).unwrap(), text);
}

#[test]
fn both_move_keys_are_declared_by_the_command() {
    let keys = crate::shell::registry().get("block.move").and_then(|c| c.shortcut).unwrap_or_default();
    assert_eq!(keys.split(", ").collect::<Vec<_>>(), ["Mod+Shift+Up", "Mod+Shift+Down"]);
}

#[test]
fn a_drag_cancelled_with_escape_or_dropped_in_place_writes_nothing() {
    let body = "one\n\n\n\ntwo\n";
    let mut p = Page::new("drag-esc", body);
    drag(&mut p, "two", |p, from| at(p, from, "one", false, 0.0), true);
    assert_eq!(p.body(), body);
    drag(&mut p, "two", |_, from| from + vec2(0.0, 1.0), false);
    assert_eq!(p.body(), body);
    drag(&mut p, "two", |p, from| at(p, from, "one", false, 0.0), false);
    assert_eq!(p.body(), "two\n\none\n", "the next drag works");
}

#[test]
fn a_divider_is_dragged_and_a_heading_moves_by_the_keys() {
    let mut p = Page::new("drag-rule", "# head\n\n---\n\ntext\n");
    p.h.hover_at(p.h.get_by_role(Role::Splitter).rect().center());
    p.h.run();
    let from = p.h.get_by_label("Move block: Divider").rect().center();
    let to = pos2(from.x, rect(&p, "text").max.y - 2.0);
    p.h.drag_at(from);
    p.h.run();
    p.h.hover_at(to);
    p.h.run();
    p.h.drop_at(to);
    p.h.run();
    assert_eq!(p.body(), "# head\n\ntext\n\n---\n");
    p.click(0);
    press(&mut p.h, MOVE, Key::ArrowDown);
    assert_eq!(p.body(), "text\n\n# head\n\n---\n");
}

#[test]
fn the_handle_of_the_focused_block_is_there_with_its_role_and_name() {
    let mut p = Page::new("handle", "one\n\ntwo\n");
    assert!(p.h.query_by_label("Move block: one").is_none());
    p.click(0);
    let node = p.h.get_by_label("Move block: one");
    assert_eq!(node.accesskit_node().role(), Role::Button);
    assert!(node.accesskit_node().description().is_some_and(|d| d.contains("+Shift+Up")));
    assert!(node.rect().max.x <= rect(&p, "one").min.x, "it stands beside the text, not over it");
}

#[test]
fn a_read_only_page_says_why_blocks_do_not_move() {
    let mut p = Page::new("move-ro", "one\n\ntwo\n");
    let manifest = p.file.parent().and_then(std::path::Path::parent).unwrap().join("workspace.json");
    let newer = std::fs::read_to_string(&manifest).unwrap().replace("notecraft-workspace1", "notecraft-workspace2");
    std::fs::write(&manifest, newer).unwrap();
    p.reopen();
    press(&mut p.h, MOVE, Key::ArrowUp);
    assert!(said(&p).contains("read-only"), "{}", said(&p));
    p.h.hover_at(rect(&p, "two").center());
    p.h.run();
    let node = p.h.get_by_label("Move block: two");
    assert!(node.accesskit_node().description().is_some_and(|d| d.contains("read-only")));
    assert_eq!(p.body(), "one\n\ntwo\n");
}

#[test]
fn a_conflicted_page_says_why_blocks_do_not_move() {
    let mut p = Page::new("move-conflict", "one\n");
    let text = std::fs::read_to_string(&p.file).unwrap().replace("one\n", "<<<<<<< HEAD\none\n=======\ntwo\n>>>>>>> other\n");
    std::fs::write(&p.file, &text).unwrap();
    p.reopen();
    press(&mut p.h, MOVE, Key::ArrowDown);
    assert!(said(&p).contains("conflict"), "{}", said(&p));
    assert_eq!(std::fs::read_to_string(&p.file).unwrap(), text);
}

#[test]
fn no_place_is_offered_where_the_type_of_the_block_would_refuse_it() {
    // HTML stands under no list item: further in, the drop still lands beside the item. A table does.
    for (moved, name, inside) in [("<div>x</div>", "<div>x</div>", false), ("| t |\n|---|\n| 1 |", "Table", true)] {
        let mut p = Page::new("drag-type", &format!("- a\n\nx\n\n{moved}\n"));
        let role = if inside { Role::Cell } else { Role::Code };
        let block = p.h.get_by_role(role).rect();
        p.h.hover_at(block.center());
        p.h.run();
        let from = p.h.get_by_label(&format!("Move block: {name}")).rect().center();
        let to = at(&p, from, "a", true, 1.0);
        p.h.drag_at(from);
        p.h.run();
        p.h.hover_at(to);
        p.h.run();
        p.h.drop_at(to);
        p.h.run();
        let want = if inside { "- a\n\n  | t |\n  |---|\n  | 1 |\n\nx\n".to_owned() } else { format!("- a\n\n{moved}\n\nx\n") };
        assert_eq!(p.body(), want, "{}", said(&p));
    }
    // Nor is a paragraph offered the first place of a callout that has no text of its own.
    let body = "> [!TIP]\n> - one\n\npara\n";
    let mut p = Page::new("drag-first", body);
    drag(&mut p, "para", |p, from| at(p, from, "one", false, 1.0), false);
    assert_eq!(p.body(), body);
    assert!(!said(&p).contains("cannot"), "nothing was tried: {}", said(&p));
}

#[test]
fn a_paragraph_is_dragged_into_an_empty_callout() {
    let mut p = Page::new("drag-empty", "> [!NOTE]\n\npara\n");
    let callout = p.h.get_by_role(Role::Note).rect();
    drag(&mut p, "para", |_, from| pos2(from.x + 16.0, callout.max.y - 2.0), false);
    assert_eq!(p.body(), "> [!NOTE]\n> &nbsp;\n>\n> para\n", "{}", said(&p));
}

#[test]
fn a_refused_move_names_the_neighbour_by_its_words_and_not_by_an_id() {
    let mut p = Page::new("move-refused", "- ## h\n\ntext\n\n- a\n");
    p.click(1);
    press(&mut p.h, MOVE, Key::ArrowUp);
    let status = said(&p);
    assert!(status.contains("“- ## h”") || status.contains("“a”"), "{status}");
    assert!(!status.contains("(block "), "{status}");
    assert_eq!(p.body(), "- ## h\n\ntext\n\n- a\n");
}
