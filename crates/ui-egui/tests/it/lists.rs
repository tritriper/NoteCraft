//! US-L1-04: lists and to-dos in the window, driven by keys and clicks (AT-L1-04-a to -f).
use std::path::PathBuf;

use egui::accesskit::{Role, Toggled};
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE};
use serde_json::json;

use crate::shell::{Scratch, harness_sized, open, press, registry, workspace};

type H = Harness<'static, NotecraftApp>;

struct Page {
    _scratch: Scratch,
    file: PathBuf,
    head: String,
    h: H,
}

impl Page {
    fn new(tag: &str, body: &str) -> Page {
        let scratch = Scratch::new(&format!("li-{tag}"));
        let (project, ids) = workspace(&scratch, &["Alpha"]);
        let dir = project.join("notecraft").join("pages");
        let file = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "md")).unwrap();
        let mut head = std::fs::read_to_string(&file).unwrap();
        head.push('\n');
        std::fs::write(&file, format!("{head}{body}")).unwrap();
        let mut app = NotecraftApp::new(registry());
        open(&mut app, &project);
        app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
        let h = harness_sized(app, vec2(1000.0, 640.0));
        Page { _scratch: scratch, file, head, h }
    }

    fn body(&self) -> String {
        let text = std::fs::read_to_string(&self.file).unwrap();
        text.strip_prefix(&self.head).unwrap_or_else(|| panic!("front matter changed: {text:?}")).to_owned()
    }

    fn type_keys(&mut self, text: &str) {
        for c in text.chars() {
            self.h.event(Event::Text(c.to_string()));
            self.h.run();
        }
    }

    fn key(&mut self, key: Key) {
        press(&mut self.h, Modifiers::NONE, key);
    }

    fn click_at(&mut self, at: egui::Pos2) {
        self.h.hover_at(at);
        self.h.drag_at(at);
        self.h.drop_at(at);
        self.h.run();
    }

    /// Clicks block `n` and puts the caret at its end.
    fn go_into(&mut self, n: usize) {
        let at = blocks(&self.h)[n].rect.center();
        self.click_at(at);
        self.key(Key::End);
    }

    fn checkbox(&self, n: usize) -> egui::Rect {
        let mut boxes: Vec<egui::Rect> = self.h.query_all_by_role(Role::CheckBox).map(|b| b.rect()).collect();
        boxes.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
        boxes[n]
    }
}

#[derive(Debug)]
struct Block {
    role: Role,
    level: Option<usize>,
    name: String,
    text: String,
    toggled: Option<Toggled>,
    focused: bool,
    rect: egui::Rect,
}

fn blocks(h: &H) -> Vec<Block> {
    let mut out: Vec<Block> = [Role::Paragraph, Role::ListItem]
        .into_iter()
        .flat_map(|role| h.query_all_by_role(role).collect::<Vec<_>>())
        .map(|n| {
            let a = n.accesskit_node();
            Block {
                role: a.role(),
                level: a.level(),
                name: a.label().unwrap_or_default(),
                text: a.value().unwrap_or_default(),
                toggled: a.toggled(),
                focused: n.is_focused(),
                rect: n.rect(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.rect.min.y.total_cmp(&b.rect.min.y));
    out
}

#[test]
fn at_l1_04_a_tab_nests_an_item_and_shift_tab_brings_it_back() {
    let mut p = Page::new("a", "- one\n- two\n");
    p.go_into(1);
    p.key(Key::Tab);
    assert_eq!(p.body(), "- one\n  - two\n");
    let b = blocks(&p.h);
    assert_eq!((b[0].level, b[1].level), (Some(1), Some(2)));
    assert!(b[1].rect.min.x > b[0].rect.min.x, "the nested item is drawn further in: {b:?}");
    assert!(b[1].focused, "Tab stays in the item: {b:?}");
    // The caret is where it was.
    p.type_keys("!");
    assert_eq!(p.body(), "- one\n  - two!\n");
    press(&mut p.h, Modifiers::SHIFT, Key::Tab);
    assert_eq!(p.body(), "- one\n- two!\n");
    assert!(blocks(&p.h)[1].focused);
}

/// Tab stays in a list item, so Escape and F6 are the ways out.
#[test]
fn tab_on_a_first_item_changes_nothing_says_so_and_escape_and_f6_still_leave() {
    let mut p = Page::new("first", "- one\n- two\n");
    for way_out in [Key::Escape, Key::F6] {
        p.go_into(0);
        p.key(Key::Tab);
        assert_eq!(p.body(), "- one\n- two\n");
        assert!(p.h.state().status().contains("not available"), "{:?}", p.h.state().status());
        assert!(blocks(&p.h)[0].focused);
        p.key(way_out);
        assert!(blocks(&p.h).iter().all(|b| !b.focused), "{way_out:?} leaves");
    }
}

#[test]
fn at_l1_04_b_a_click_or_mod_enter_ticks_a_to_do() {
    let mut p = Page::new("b", "- [ ] milk\n  - [x] oats\n");
    let b = blocks(&p.h);
    assert_eq!((b[0].role, b[0].toggled, b[1].toggled), (Role::ListItem, Some(Toggled::False), Some(Toggled::True)), "{b:?}");
    let at = p.checkbox(0).center();
    p.click_at(at);
    assert_eq!(p.body(), "- [x] milk\n  - [x] oats\n");
    assert_eq!(blocks(&p.h)[0].toggled, Some(Toggled::True));
    p.go_into(1);
    press(&mut p.h, Modifiers::COMMAND, Key::Enter);
    assert_eq!(p.body(), "- [x] milk\n  - [ ] oats\n");
    assert_eq!(blocks(&p.h)[1].toggled, Some(Toggled::False));
}

#[test]
fn at_l1_04_c_enter_in_an_empty_item_makes_a_paragraph() {
    let mut p = Page::new("c", "- one\n");
    p.go_into(0);
    p.key(Key::Enter);
    assert_eq!(blocks(&p.h).len(), 2);
    assert_eq!(blocks(&p.h)[1].role, Role::ListItem);
    p.key(Key::Enter);
    let b = blocks(&p.h);
    assert_eq!((b.len(), b[1].role, b[1].focused), (2, Role::Paragraph, true), "{b:?}");
    p.type_keys("done");
    assert_eq!(p.body(), "- one\n\ndone\n");
}

#[test]
fn at_l1_04_e_enter_in_an_empty_item_two_levels_deep_moves_out_one_level_at_a_time() {
    let mut p = Page::new("e", "- a\n  - b\n    - &nbsp;\n");
    p.go_into(2);
    for level in [Some(2), Some(1)] {
        p.key(Key::Enter);
        let b = blocks(&p.h);
        assert_eq!((b.len(), b[2].role, b[2].level, b[2].focused), (3, Role::ListItem, level, true), "{b:?}");
    }
    p.key(Key::Enter);
    let b = blocks(&p.h);
    assert_eq!((b.len(), b[2].role, b[2].focused), (3, Role::Paragraph, true), "{b:?}");
    assert_eq!(p.body(), "- a\n  - b\n\n&nbsp;\n");
}

#[test]
fn at_l1_04_f_ticking_one_item_of_a_loose_list_keeps_the_other_lines() {
    let mut p = Page::new("f", "* [ ] a\n\n* [ ] b\n\n* [ ] c\n");
    let at = p.checkbox(1).center();
    p.click_at(at);
    assert_eq!(p.body(), "* [ ] a\n\n* [x] b\n\n* [ ] c\n");
}

#[test]
fn at_l1_04_f_enter_then_tab_at_the_end_of_a_list_keeps_the_other_bytes() {
    for (tag, body, last, changed) in [
        ("tab-two", "* a\n* b\n\n- keep\n", 1, "* a\n* b\n  * &nbsp;\n\n- keep\n"),
        ("tab-loose", "- a\n\n- b\n- c\n", 2, "- a\n\n- b\n- c\n  - &nbsp;\n"),
    ] {
        let mut p = Page::new(tag, body);
        p.go_into(last);
        p.key(Key::Enter);
        p.key(Key::Tab);
        assert_eq!(p.body(), changed);
    }
}

/// Tab still leaves a paragraph (no trap), and says why it did not nest.
#[test]
fn tab_on_a_paragraph_says_there_is_nothing_to_indent_under() {
    let mut p = Page::new("para", "one\n\ntwo\n");
    p.go_into(1);
    p.key(Key::Tab);
    assert_eq!(p.body(), "one\n\ntwo\n");
    assert!(p.h.state().status().contains("Nothing to indent under"), "{:?}", p.h.state().status());
    assert!(blocks(&p.h).iter().all(|b| !b.focused));
}

#[test]
fn at_l1_04_d_an_item_added_in_the_middle_renumbers_the_list() {
    let mut p = Page::new("d", "1. one\n2. three\n");
    p.go_into(0);
    p.key(Key::Enter);
    p.type_keys("two");
    assert_eq!(p.body(), "1. one\n2. two\n3. three\n");
    let names: Vec<String> = blocks(&p.h).into_iter().map(|b| b.name).collect();
    assert_eq!(names, ["1. one", "2. two", "3. three"], "the number shown is part of the name");
}

#[test]
fn typing_a_list_mark_and_a_space_starts_a_list_and_undo_gives_the_mark_back() {
    let mut p = Page::new("mark", "&nbsp;\n");
    let at = blocks(&p.h)[0].rect.center();
    p.click_at(at);
    p.type_keys("[] milk");
    assert_eq!(p.body(), "- [ ] milk\n");
    let b = blocks(&p.h);
    assert_eq!((b[0].role, b[0].text.as_str(), b[0].focused), (Role::ListItem, "milk", true), "{b:?}");
    press(&mut p.h, Modifiers::COMMAND, Key::Z);
    press(&mut p.h, Modifiers::COMMAND, Key::Z);
    let b = blocks(&p.h);
    assert_eq!((b[0].role, b[0].text.as_str()), (Role::Paragraph, "[] "), "{b:?}");
}
