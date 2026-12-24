//! US-L1-07 in the window: the slash insertion menu (SPEC §5.1.6).
use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_engine::Registry;
use notecraft_ui_egui::UI_SLASH_MENU;
use serde_json::{Value, json};

use crate::editor::{Page, texts};
use crate::shell::press;

fn typed(p: &mut Page, text: &str) {
    for c in text.chars() {
        p.type_text(&c.to_string());
    }
}

/// The menu's entries as assistive technology hears them: (name, selected).
fn options(p: &Page) -> Vec<(String, bool)> {
    let mut found: Vec<(f32, String, bool)> =
        p.h.query_all_by_role(Role::ListBoxOption)
            .map(|n| {
                let a = n.accesskit_node();
                (n.rect().min.y, a.label().unwrap_or_default(), a.is_selected() == Some(true))
            })
            .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|f| (f.1, f.2)).collect()
}

fn names(p: &Page) -> Vec<String> {
    options(p).into_iter().map(|o| o.0).collect()
}

/// The blocks of the page as the engine reads them: (type, level, text).
fn kinds(p: &mut Page) -> Vec<(String, u64, String)> {
    let id = p.id().to_owned();
    let found = p.h.state_mut().run_command("page.get", &json!({ "page": id, "format": "blocks" })).unwrap();
    let text = |b: &Value, k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let list = found["blocks"].as_array().unwrap().iter();
    list.map(|b| (text(b, "type"), b["level"].as_u64().unwrap_or(0), text(b, "markdown"))).collect()
}

fn kind(ty: &str, level: u64, text: &str) -> (String, u64, String) {
    (ty.to_owned(), level, text.to_owned())
}

/// What a screen reader is on: the marked entry while the menu is open, else the block.
fn heard(p: &Page) -> Option<String> {
    let node = p.h.query_all(egui_kittest::kittest::By::new().predicate(|n| n.is_focused())).next()?;
    let a = node.accesskit_node();
    a.value().or_else(|| a.label())
}

#[test]
fn at_l1_07_a_tit_in_an_empty_block_offers_the_headings_and_enter_takes_the_first() {
    let mut p = Page::new("slash-a", "");
    p.click(0);
    typed(&mut p, "/tit");
    let found = options(&p);
    assert_eq!(found.iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), ["Heading 1", "Heading 2", "Heading 3"]);
    assert_eq!(found.iter().map(|o| o.1).collect::<Vec<_>>(), [true, false, false], "the first is chosen");
    assert_eq!(heard(&p).as_deref(), Some("Heading 1"), "the marked entry is announced");
    assert_eq!(texts(&p.h), ["/tit"], "and the text goes on in the block");
    p.key(Key::Enter);
    assert!(names(&p).is_empty());
    assert_eq!(kinds(&mut p), [kind("heading", 1, "")], "the empty block is turned");
    typed(&mut p, "Hi");
    assert_eq!(p.body(), "# Hi\n");
    p.undo();
    p.undo();
    assert_eq!(kinds(&mut p), [kind("paragraph", 0, "/tit")], "one undo brings back what was typed");
}

#[test]
fn after_text_the_block_is_inserted_after_in_one_undo_step_and_arrows_choose() {
    let mut p = Page::new("slash-after", "hello\n\nlast\n");
    p.click(0);
    p.key(Key::End);
    typed(&mut p, " /tit");
    p.key(Key::ArrowDown);
    assert_eq!(options(&p).iter().position(|o| o.1), Some(1));
    p.key(Key::ArrowUp);
    p.key(Key::ArrowUp);
    assert_eq!(options(&p).iter().position(|o| o.1), Some(2), "up from the first goes to the last");
    p.key(Key::Enter);
    assert_eq!(kinds(&mut p), [kind("paragraph", 0, "hello"), kind("heading", 3, ""), kind("paragraph", 0, "last")]);
    typed(&mut p, "x");
    assert_eq!(kinds(&mut p)[1], kind("heading", 3, "x"), "the caret is in the new block");
    p.undo();
    p.undo();
    assert_eq!(kinds(&mut p), [kind("paragraph", 0, "hello /tit"), kind("paragraph", 0, "last")]);
}

#[test]
fn at_l1_07_b_escape_closes_the_menu_and_keeps_the_text() {
    let mut p = Page::new("slash-b", "");
    p.click(0);
    typed(&mut p, "/tit");
    assert!(!names(&p).is_empty());
    p.key(Key::Escape);
    assert!(names(&p).is_empty());
    assert_eq!(heard(&p).as_deref(), Some("/tit"), "the focus stays in the text");
    typed(&mut p, "le");
    assert!(names(&p).is_empty(), "it does not come back");
    assert_eq!(kinds(&mut p), [kind("paragraph", 0, "/title")]);
}

#[test]
fn at_l1_07_c_every_block_type_is_listed_with_a_name_and_makes_that_type() {
    // The types the engine can insert, as `block.insert` names them.
    let registry = Registry::builtin();
    let fields = registry.get("block.insert").unwrap().params.0;
    let said = fields.iter().find(|f| f.name == "type").unwrap().description;
    let engine: Vec<&str> = said.split([',', ' ']).filter(|w| !w.is_empty() && *w != "or").collect();
    assert!(engine.len() >= 10, "{engine:?}");

    let mut p = Page::new("slash-c", "");
    p.click(0);
    typed(&mut p, "/");
    let listed = names(&p);
    let inside = p.h.get_by_role_and_label(Role::ListBox, "Insert a block").query_all_by_role(Role::ListBoxOption).count();
    assert_eq!(inside, listed.len(), "every entry is in the list box");
    assert!(listed.iter().all(|n| !n.trim().is_empty()), "{listed:?}");
    let distinct: std::collections::HashSet<&String> = listed.iter().collect();
    assert_eq!(distinct.len(), listed.len(), "{listed:?}");
    assert!(listed.iter().any(|n| n == "Link to page"), "{listed:?}");
    p.key(Key::Escape);
    p.key(Key::Backspace);
    let mut made = std::collections::HashSet::new();
    for (i, name) in listed.iter().enumerate().filter(|(_, n)| *n != "Link to page") {
        typed(&mut p, "/");
        for _ in 0..i {
            p.key(Key::ArrowDown);
        }
        p.key(Key::Enter);
        let now = kinds(&mut p);
        assert_eq!(now.len(), 1, "{name}: {now:?}");
        made.insert(now[0].0.clone());
        p.undo();
        p.undo();
        p.click(0);
    }
    for ty in engine {
        assert!(made.contains(ty), "no entry of the menu makes a {ty}: add one ({made:?})");
    }
}

#[test]
fn the_filter_reads_names_and_aliases_without_case_or_accents() {
    let mut p = Page::new("slash-filter", "");
    p.click(0);
    for (query, first) in [("h2", "Heading 2"), ("todo", "To-do"), ("check", "To-do"), ("TÍT", "Heading 1"), ("heading 3", "Heading 3")] {
        typed(&mut p, &format!("/{query}"));
        assert_eq!(names(&p).first().map(String::as_str), Some(first), "{query}");
        p.key(Key::Escape);
        press(&mut p.h, Modifiers::COMMAND, Key::A);
        p.key(Key::Backspace);
    }
}

#[test]
fn a_space_on_no_match_closes_the_menu_and_enter_then_splits() {
    let mut p = Page::new("slash-space", "");
    p.click(0);
    typed(&mut p, "/bulleted ");
    assert!(!names(&p).is_empty(), "a space in a name keeps it open");
    typed(&mut p, "zz");
    assert!(names(&p).is_empty());
    p.h.get_by_label("No matching block");
    typed(&mut p, " ");
    assert!(p.h.query_by_label("No matching block").is_none());
    p.key(Key::Enter);
    typed(&mut p, "n");
    assert_eq!(kinds(&mut p).iter().map(|k| k.2.as_str()).collect::<Vec<_>>(), ["/bulleted zz ", "n"]);
}

#[test]
fn it_does_not_open_in_code_a_path_a_date_or_a_link_address() {
    for (tag, body, after) in
        [("code", "```\nx\n```\n", " /"), ("span", "`a b`\n", ""), ("path", "a\n", "/b"), ("date", "1\n", "/2"), ("word", "ab\n", "/")]
    {
        let mut p = Page::new(&format!("slash-{tag}"), body);
        p.click(0);
        p.key(Key::End);
        if tag == "span" {
            p.key(Key::ArrowLeft);
            typed(&mut p, " /");
        } else {
            typed(&mut p, after);
        }
        assert!(names(&p).is_empty(), "{tag}: {:?}", texts(&p.h));
    }
    let mut p = Page::new("slash-link", "[a](<x >)\n");
    p.click(0);
    p.key(Key::End);
    for _ in 0..2 {
        p.key(Key::ArrowLeft);
    }
    typed(&mut p, "/");
    assert!(names(&p).is_empty(), "{:?}", texts(&p.h));
}

#[test]
fn a_click_takes_an_entry_and_a_divider_replaces_the_empty_block() {
    let mut p = Page::new("slash-click", "a\n\nb\n");
    p.click(0);
    p.key(Key::End);
    p.key(Key::Enter);
    typed(&mut p, "/div");
    let entry = p.h.get_by_role_and_label(Role::ListBoxOption, "Divider").rect().center();
    p.click_at(entry);
    assert_eq!(kinds(&mut p).iter().map(|k| k.0.as_str()).collect::<Vec<_>>(), ["paragraph", "divider", "paragraph"]);
    typed(&mut p, "c");
    assert_eq!(p.body(), "a\n\n---\n\ncb\n", "the caret went past the divider");
    p.undo();
    p.undo();
    assert_eq!(texts(&p.h), ["a", "/div", "b"]);
}

#[test]
fn link_to_page_opens_the_page_picker_and_the_link_takes_the_place_of_what_was_typed() {
    let mut p = Page::new("slash-page", "");
    p.click(0);
    typed(&mut p, "see /link");
    assert_eq!(names(&p), ["Link to page"]);
    p.key(Key::Enter);
    p.key(Key::Enter);
    let body = p.body();
    assert!(body.starts_with("see [Alpha](") && !body.contains("/link"), "{body:?}");
    p.undo();
    assert_eq!(texts(&p.h), ["see /link"]);
}

#[test]
fn the_window_command_opens_the_menu_without_writing_and_refuses_where_it_cannot() {
    let mut p = Page::new("slash-cmd", "text\n\n```\nx\n```\n");
    p.click(0);
    p.key(Key::End);
    p.h.state_mut().run_command(UI_SLASH_MENU, &json!({})).unwrap();
    p.h.run();
    assert!(names(&p).len() > 5);
    assert_eq!(p.body(), "text\n\n```\nx\n```\n", "nothing is written");
    typed(&mut p, "quote");
    p.key(Key::Enter);
    assert_eq!(kinds(&mut p).iter().map(|k| k.0.as_str()).collect::<Vec<_>>(), ["paragraph", "quote", "code"]);
    assert_eq!(kinds(&mut p)[0].2, "text");
    p.click(1);
    let refused = p.h.state_mut().run_command(UI_SLASH_MENU, &json!({})).unwrap_err();
    assert_eq!(refused.details["reason"], "no_menu", "{refused:?}");
}
