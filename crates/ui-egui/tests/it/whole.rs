//! AT-L1-08-d (SPEC §5.1.7): blocks without text, a divider or a block shown as source, take the
//! focus as a whole; the keys move, delete and leave them, and their menu opens.

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};

use crate::editor::Page;
use crate::shell::press;

/// Ctrl: the test window says it runs on Linux on every machine.
const MOD: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;
const BODY: &str = "a\n\n---\n\n<div>\nx\n</div>\n\nb\n";

/// The role, name and description of the block with the focus.
fn focused(p: &Page) -> Option<(Role, String, String)> {
    [Role::Paragraph, Role::Splitter, Role::Code, Role::Cell, Role::ColumnHeader]
        .into_iter()
        .flat_map(|r| p.h.query_all_by_role(r).collect::<Vec<_>>())
        .find(|n| n.is_focused())
        .map(|n| (n.accesskit_node().role(), n.accesskit_node().label().unwrap_or_default(), n.accesskit_node().description().unwrap_or_default()))
}

fn role(p: &Page) -> Option<Role> {
    focused(p).map(|f| f.0)
}

/// The caret in the first block, then `downs` presses of Down.
fn walk(p: &mut Page, downs: usize) {
    p.click(0);
    for _ in 0..downs {
        p.key(Key::ArrowDown);
    }
}

#[test]
fn at_l1_08_d_the_arrows_stop_on_a_divider_and_a_source_block_which_say_what_they_are() {
    let mut p = Page::new("wh-walk", BODY);
    for (next, back) in [(Key::ArrowDown, Key::ArrowUp), (Key::ArrowRight, Key::ArrowLeft)] {
        walk(&mut p, 0);
        press(&mut p.h, MOD, Key::End);
        p.key(next);
        let (role, name, about) = focused(&p).expect("a focused block");
        assert_eq!((role, name.as_str()), (Role::Splitter, "Divider"));
        assert!(about.contains("Delete removes it"), "{about}");
        p.key(next);
        let (role, name, about) = focused(&p).expect("a focused block");
        assert_eq!((role, name.as_str()), (Role::Code, "Block shown as source: <div>"));
        assert!(about.contains("Enter adds a paragraph"), "{about}");
        p.key(next);
        assert_eq!(focused(&p).map(|f| f.1).as_deref(), Some("b"));
        press(&mut p.h, MOD, Key::Home);
        p.key(back);
        p.key(back);
        assert_eq!(self::role(&p), Some(Role::Splitter));
        p.key(back);
        assert_eq!(focused(&p).map(|f| f.1).as_deref(), Some("a"));
    }
    assert_eq!(p.body(), BODY);
}

#[test]
fn at_l1_08_d_the_focused_block_is_moved_and_deleted_each_as_one_undo_step() {
    let mut p = Page::new("wh-move", BODY);
    walk(&mut p, 1);
    press(&mut p.h, MOD | SHIFT, Key::ArrowDown);
    assert_eq!(p.body(), "a\n\n<div>\nx\n</div>\n\n---\n\nb\n");
    assert_eq!(role(&p), Some(Role::Splitter), "the focus follows the block");
    press(&mut p.h, MOD | SHIFT, Key::ArrowUp);
    assert_eq!(p.body(), BODY);
    // Delete goes on to the text after it, Backspace to the text before it.
    for (downs, key, body, caret) in [
        (1, Key::Delete, "a\n\n<div>\nx\n</div>\n\nb\n", "b"),
        (1, Key::Backspace, "a\n\n<div>\nx\n</div>\n\nb\n", "a"),
        (2, Key::Delete, "a\n\n---\n\nb\n", "b"),
        (2, Key::Backspace, "a\n\n---\n\nb\n", "a"),
    ] {
        walk(&mut p, downs);
        p.key(key);
        assert_eq!(p.body(), body, "{downs} {key:?}");
        assert_eq!(focused(&p).map(|f| f.1).as_deref(), Some(caret), "{downs} {key:?}");
        p.undo();
        assert_eq!(p.body(), BODY, "one undo step");
    }
}

#[test]
fn at_l1_08_d_enter_adds_a_paragraph_after_it_and_a_letter_says_what_to_do() {
    let mut p = Page::new("wh-enter", BODY);
    walk(&mut p, 1);
    for input in [Event::Text("x".to_owned()), Event::Paste("y".to_owned()), Event::Cut] {
        p.h.event(input.clone());
        p.h.run();
        assert_eq!(p.body(), BODY, "{input:?}");
        assert!(p.h.state().status().contains("Enter adds a paragraph"), "{input:?}: {}", p.h.state().status());
    }
    press(&mut p.h, MOD, Key::B);
    press(&mut p.h, MOD, Key::K);
    assert_eq!((p.body().as_str(), role(&p)), (BODY, Some(Role::Splitter)));
    p.key(Key::Enter);
    p.type_text("new");
    assert_eq!(p.body(), "a\n\n---\n\nnew\n\n<div>\nx\n</div>\n\nb\n");
}

#[test]
fn at_l1_08_d_its_menu_opens_with_the_keys_and_the_handle_and_a_click_chooses_it() {
    let mut p = Page::new("wh-menu", BODY);
    walk(&mut p, 1);
    for (mods, key) in [(MOD | SHIFT, Key::Enter), (SHIFT, Key::F10), (Modifiers::NONE, Key::Menu)] {
        press(&mut p.h, mods, key);
        assert!(p.h.get_by_label("Move up").is_focused(), "{key:?}");
        p.key(Key::Escape);
        assert!(p.h.query_by_label("Move up").is_none(), "{key:?}");
        assert_eq!(role(&p), Some(Role::Splitter), "the focus is back on the block");
    }
    press(&mut p.h, MOD | SHIFT, Key::Enter);
    p.key(Key::Enter);
    assert_eq!((p.body().starts_with("---\n\na\n"), role(&p)), (true, Some(Role::Splitter)), "{}", p.body());
    p.undo();
    let source = p.h.get_by_role(Role::Code).rect().center();
    p.click_at(source);
    assert_eq!(role(&p), Some(Role::Code));
    let handle = p.h.get_by_label("Move block: <div>\nx\n</div>").rect().center();
    p.click_at(handle);
    p.h.get_by_label("Delete block").click();
    p.h.run();
    assert_eq!(p.body(), "a\n\n---\n\nb\n");
    p.type_text("z");
    assert_eq!(p.body(), "a\n\n---\n\nzb\n", "the caret is in the text after it");
}

#[test]
fn a_page_of_one_block_without_text_has_no_trap_and_can_be_emptied() {
    let mut p = Page::new("wh-one", "---\n");
    let at = p.h.get_by_role(Role::Splitter).rect().center();
    p.click_at(at);
    assert_eq!(role(&p), Some(Role::Splitter));
    p.key(Key::ArrowUp);
    assert_eq!(role(&p), Some(Role::Splitter), "nowhere to go");
    for (mods, key) in [(Modifiers::NONE, Key::Tab), (SHIFT, Key::Tab), (Modifiers::NONE, Key::Escape), (Modifiers::NONE, Key::F6)] {
        p.click_at(at);
        press(&mut p.h, mods, key);
        assert_ne!(role(&p), Some(Role::Splitter), "{mods:?} {key:?} leaves");
    }
    p.click_at(at);
    p.key(Key::Delete);
    assert_eq!(p.body(), "");
    p.type_text("x");
    assert_eq!(p.body(), "x\n");
}

#[test]
fn a_block_inside_a_closed_toggle_is_not_stopped_on() {
    let mut p = Page::new("wh-shut", "<details>\n<summary>t</summary>\n\n---\n\n</details>\n\nafter\n");
    walk(&mut p, 0);
    p.key(Key::ArrowDown);
    assert_eq!(role(&p), Some(Role::Splitter));
    p.key(Key::ArrowUp);
    press(&mut p.h, MOD, Key::Enter);
    p.key(Key::ArrowDown);
    assert_eq!(focused(&p).map(|f| f.1).as_deref(), Some("after"));
}
