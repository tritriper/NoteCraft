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
    // The space before the `/` was there before the menu: it stays.
    assert_eq!(kinds(&mut p), [kind("paragraph", 0, "hello "), kind("heading", 3, ""), kind("paragraph", 0, "last")]);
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

/// Puts the caret `left` characters before the end of the block that was clicked.
fn back(p: &mut Page, left: usize) {
    p.key(Key::End);
    for _ in 0..left {
        p.key(Key::ArrowLeft);
    }
}

#[test]
fn a_caret_that_leaves_what_was_typed_closes_the_menu_and_nothing_is_lost() {
    // Before a word: End would make the word part of the query.
    let mut p = Page::new("slash-end", "see the code\n");
    p.click(0);
    back(&mut p, 4);
    typed(&mut p, "/");
    assert!(!names(&p).is_empty());
    p.key(Key::End);
    assert!(names(&p).is_empty());
    p.key(Key::Enter);
    assert_eq!(kinds(&mut p)[0], kind("paragraph", 0, "see the /code"));
    // Opened by the command in the middle of a word.
    let mut p = Page::new("slash-mid", "abcode\n");
    p.click(0);
    back(&mut p, 4);
    p.h.state_mut().run_command(UI_SLASH_MENU, &json!({})).unwrap();
    p.h.run();
    p.key(Key::End);
    p.key(Key::Enter);
    assert_eq!(kinds(&mut p)[0], kind("paragraph", 0, "abcode"));
    // Into the query, and away and back again.
    for (tag, moves) in [("left", vec![Key::ArrowLeft]), ("home", vec![Key::Home]), ("round", vec![Key::ArrowLeft, Key::ArrowRight])] {
        let mut p = Page::new(&format!("slash-{tag}"), "");
        p.click(0);
        typed(&mut p, "/tit");
        for k in moves {
            p.key(k);
        }
        assert!(names(&p).is_empty(), "{tag}");
        p.key(Key::Enter);
        let now = kinds(&mut p);
        assert!(now.iter().all(|k| k.0 == "paragraph"), "{tag}: {now:?}");
        assert_eq!(now.iter().map(|k| k.2.as_str()).collect::<String>(), "/tit", "{tag}");
    }
    // Another client moves the caret.
    let mut p = Page::new("slash-client", "");
    p.click(0);
    typed(&mut p, "/tit");
    let id = p.id().to_owned();
    let found = p.h.state_mut().run_command("page.get", &json!({ "page": id, "format": "blocks" })).unwrap();
    let block = found["blocks"][0]["block"].clone();
    p.h.state_mut().run_command("select.set", &json!({ "page": id, "block": block, "from": 0, "to": 0 })).unwrap();
    p.h.run();
    assert!(names(&p).is_empty());
}

#[test]
fn backspace_in_the_query_keeps_the_menu_and_a_choice_takes_only_the_slash_and_the_query() {
    let mut p = Page::new("slash-back", "one two\n");
    p.click(0);
    p.key(Key::End);
    typed(&mut p, " /quox");
    p.key(Key::Backspace);
    assert_eq!(names(&p), ["Quote"]);
    p.key(Key::Enter);
    assert_eq!(kinds(&mut p), [kind("paragraph", 0, "one two "), kind("quote", 0, "")]);
}

#[test]
fn after_every_choice_what_is_typed_goes_into_the_page() {
    let mut p = Page::new("slash-all", "");
    p.click(0);
    typed(&mut p, "/");
    let listed = names(&p);
    let table = "| a |\n|---|\n| 1 |\n";
    for (tag, body) in [("empty", String::new()), ("table", format!("hello\n\n{table}")), ("rule", "x\n\n---\n".to_owned())] {
        // Only a divider leaves the caret somewhere else than the block it made or changed.
        for name in listed.iter().filter(|n| body.is_empty() || *n == "Divider") {
            let mut p = Page::new(&format!("slash-z-{tag}"), &body);
            p.click(0);
            if !body.is_empty() {
                p.key(Key::End);
                p.key(Key::Enter);
            }
            typed(&mut p, "/");
            let at = names(&p).iter().position(|n| n == name).unwrap();
            for _ in 0..at {
                p.key(Key::ArrowDown);
            }
            p.key(Key::Enter);
            if name == "Link to page" {
                p.key(Key::Enter);
            }
            typed(&mut p, "z");
            assert!(p.body().contains('z'), "{tag}, {name}: {:?} {}", p.body(), p.h.state().status());
        }
    }
}

/// Puts the caret at the end of the `n`th block or list item.
fn at_end_of(p: &mut Page, n: usize) {
    let roles = [Role::Paragraph, Role::ListItem];
    let mut all: Vec<egui::Rect> = roles.into_iter().flat_map(|r| p.h.query_all_by_role(r).map(|n| n.rect()).collect::<Vec<_>>()).collect();
    all.sort_by(|a, b| a.min.y.total_cmp(&b.min.y));
    let at = all[n].center();
    p.click_at(at);
    p.key(Key::End);
}

#[test]
fn in_a_nested_list_the_new_block_stays_beside_its_item_and_no_item_is_lost() {
    for (entry, typed_after) in [("/quote", "Z"), ("/div", ""), ("/code", "Z"), ("/text", "Z")] {
        // After an item with text, and on an empty item.
        for (tag, body, pre) in [("full", "- a\n  - b\n  - c\n", " "), ("empty", "- a\n  - b\n  - \n  - c\n", "")] {
            let mut p = Page::new(&format!("slash-nest-{tag}"), body);
            at_end_of(&mut p, if tag == "full" { 1 } else { 2 });
            typed(&mut p, &format!("{pre}{entry}"));
            p.key(Key::Enter);
            typed(&mut p, typed_after);
            let file = p.body();
            let at = |what: &str| file.find(what).unwrap_or_else(|| panic!("{tag} {entry}: {what:?} is not in {file:?}"));
            let new = match entry {
                "/div" => at("---"),
                _ => at("Z"),
            };
            assert!(at("- b") < new && new < at("  - c"), "{tag} {entry}: {file:?}");
            let items = kinds(&mut p).iter().filter(|k| k.0 == "bulleted").count();
            // An empty item turned into a quote is the quote, in its place.
            let were = if tag == "full" || entry == "/quote" { 3 } else { 4 };
            assert!(items >= were, "{tag} {entry}: {file:?}");
        }
    }
    // A list item holds no heading: it goes after the list, and every item stays where it was.
    let mut p = Page::new("slash-nest-h", "- a\n  - b\n  - \n  - c\n");
    at_end_of(&mut p, 2);
    typed(&mut p, "/h1");
    p.key(Key::Enter);
    typed(&mut p, "Z");
    let file = p.body();
    assert!(file.find("  - c").unwrap() < file.find("# Z").unwrap(), "{file:?}");
}

#[test]
fn the_window_command_works_on_the_new_paragraph_line() {
    for (tag, body) in [("blank", ""), ("after-rule", "a\n\n---\n")] {
        let mut p = Page::new(&format!("slash-new-{tag}"), body);
        p.click(0);
        if !body.is_empty() {
            // Onto the divider, then under it.
            p.key(Key::ArrowDown);
            p.key(Key::ArrowDown);
        }
        p.h.state_mut().run_command(UI_SLASH_MENU, &json!({})).unwrap();
        p.h.run();
        typed(&mut p, "h2");
        p.key(Key::Enter);
        typed(&mut p, "Z");
        assert_eq!(p.body(), format!("{body}{}## Z\n", if body.is_empty() { "" } else { "\n" }), "{tag}");
    }
}

#[test]
fn the_menu_leaves_the_typed_line_in_sight_and_scrolls_to_the_marked_entry() {
    let body: String = (0..14).map(|i| format!("line {i}\n\n")).collect();
    for (n, height) in [(1, 500.0), (7, 500.0), (10, 500.0), (3, 260.0)] {
        let mut p = Page::new("slash-place", &body);
        p.h.set_size(egui::vec2(1000.0, height));
        p.h.run();
        p.click(n);
        p.key(Key::End);
        typed(&mut p, " /");
        let line = crate::editor::blocks(&p.h)[n].rect;
        assert!(!names(&p).is_empty(), "{n}/{height}: {:?}", texts(&p.h));
        let area = |p: &Page| p.h.ctx.memory(|m| m.area_rect(egui::Id::unique("nc-slash"))).unwrap();
        let menu = area(&p);
        assert!(menu.top() >= 0.0 && menu.bottom() <= height, "{n}/{height}: {menu:?}");
        assert!(!menu.intersects(line.shrink(4.0)), "{n}/{height}: {menu:?} covers {line:?}");
        // Up from the first entry: the last one.
        p.key(Key::ArrowUp);
        let marked = p.h.get_by_role_and_label(Role::ListBoxOption, "Link to page").rect();
        assert!(area(&p).contains_rect(marked.shrink(1.0)), "{n}/{height}: {marked:?} is out of {:?}", area(&p));
    }
}

#[test]
fn the_focus_going_elsewhere_closes_the_menu_wherever_the_mouse_rests() {
    let mut p = Page::new("slash-focus", "");
    p.click(0);
    typed(&mut p, "/");
    let over = p.h.get_by_role_and_label(Role::ListBoxOption, "Heading 1").rect().center();
    p.h.hover_at(over);
    p.h.run();
    p.key(Key::F6);
    assert!(names(&p).is_empty());
}

#[test]
fn pasting_a_slash_and_a_conflicted_or_read_only_page_open_no_menu() {
    let mut p = Page::new("slash-paste", "");
    p.click(0);
    p.h.event(egui::Event::Paste("/".to_owned()));
    p.h.run();
    assert_eq!(texts(&p.h), ["/"]);
    assert!(names(&p).is_empty());
    let marked = "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> other\n";
    let mut p = Page::new("slash-conflict", marked);
    typed(&mut p, "/");
    assert!(names(&p).is_empty());
    assert!(p.h.state_mut().run_command(UI_SLASH_MENU, &json!({})).is_err());
    assert_eq!(p.body(), marked);
    let mut p = Page::new("slash-ro", "text\n");
    let manifest = p.project().join("notecraft").join("workspace.json");
    let newer = std::fs::read_to_string(&manifest).unwrap().replace("notecraft-workspace1", "notecraft-workspace2");
    std::fs::write(&manifest, newer).unwrap();
    p.reopen();
    p.click(0);
    typed(&mut p, " /");
    assert!(names(&p).is_empty());
    assert!(p.h.state_mut().run_command(UI_SLASH_MENU, &json!({})).is_err());
    assert_eq!(p.body(), "text\n");
}

#[test]
fn hostile_text_around_and_after_the_slash_never_fails() {
    let long = "a".repeat(5000);
    let bodies = ["**bold**\n", "[x](y.md) é\u{301} 👨‍👩‍👧\n", "s\n\n| a |\n|---|\n\n<!-- c -->\n", "s\n\n> > - deep\n", "`\n", "\u{202e}rtl\n"];
    let queries = ["\u{0}", "éééé", "\u{202e}h1", "]](", "İ", "**", "`", "<!--", "h1", long.as_str()];
    for (i, body) in bodies.into_iter().enumerate() {
        let mut p = Page::new(&format!("slash-hostile-{i}"), body);
        p.click(0);
        for q in queries {
            p.key(Key::End);
            p.type_text(" ");
            p.type_text("/");
            p.type_text(q);
            p.key(Key::Enter);
        }
        assert!(!p.body().is_empty());
    }
}

/// An item is nested when it is under an item, not when it is in a quote.
#[test]
fn an_empty_item_in_a_quote_is_turned_into_the_chosen_block() {
    let mut p = Page::new("slash-quote-item", "> q\n>\n> - a\n");
    at_end_of(&mut p, 0);
    p.key(Key::Enter);
    typed(&mut p, "/code");
    p.key(Key::Enter);
    typed(&mut p, "Z");
    let made: Vec<String> = kinds(&mut p).into_iter().map(|k| k.0).collect();
    assert_eq!(made, ["quote", "bulleted", "code"], "{:?}", p.body());
}

#[test]
fn escape_from_a_menu_opened_on_the_empty_line_leaves_the_file_as_it_was() {
    let body = "a\n\n---\n";
    let mut p = Page::new("slash-given-up", body);
    p.click(0);
    p.key(Key::ArrowDown);
    p.key(Key::ArrowDown);
    p.h.state_mut().run_command(UI_SLASH_MENU, &json!({})).unwrap();
    p.h.run();
    p.key(Key::Escape);
    assert!(names(&p).is_empty());
    assert_eq!(p.body(), body);
    p.type_text("z");
    assert_eq!(p.body(), format!("{body}\nz\n"), "the empty line still has the focus");
}

#[test]
fn a_press_on_the_bar_or_the_edge_of_the_menu_keeps_it_and_the_text_goes_on() {
    let mut p = Page::new("slash-bar", "a \n");
    p.click(0);
    press(&mut p.h, egui::Modifiers::COMMAND, Key::End);
    typed(&mut p, " /");
    let area = p.h.ctx.memory(|m| m.area_rect(egui::Id::unique("nc-slash"))).unwrap();
    let before = names(&p).len();
    for at in [area.right_center() - egui::vec2(9.0, 0.0), area.left_top() + egui::vec2(2.0, 2.0)] {
        p.click_at(at);
        assert_eq!(names(&p).len(), before, "the menu stays open");
    }
    typed(&mut p, "h1");
    assert!(texts(&p.h)[0].ends_with("/h1"), "{:?}", texts(&p.h));
    assert!(names(&p).len() < before, "and the letters filter it");
}
