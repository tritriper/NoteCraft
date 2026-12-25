//! US-L1-14 in the window: selecting with keys and the pointer, the mark shortcuts, the link
//! field, driven by events and read back from the file.

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};

use crate::editor::{Page, blocks, texts};
use crate::shell::press;

const SHIFT: Modifiers = Modifiers::SHIFT;
const COMMAND: Modifiers = Modifiers::COMMAND;

/// The selected part of the focused block's text, as assistive technology is told.
fn selected(p: &Page) -> String {
    let node = [Role::Paragraph, Role::Heading]
        .into_iter()
        .flat_map(|r| p.h.query_all_by_role(r).collect::<Vec<_>>())
        .find(|n| n.is_focused())
        .expect("a focused block");
    node.accesskit_node().text_selection().map(|r| r.text()).unwrap_or_default()
}

fn start_of(p: &mut Page, n: usize) {
    p.click(n);
    press(&mut p.h, COMMAND, Key::Home);
}

/// Selects `count` characters from character `from` of block `n` with the keyboard.
fn select(p: &mut Page, n: usize, from: usize, count: usize) {
    start_of(p, n);
    for _ in 0..from {
        p.key(Key::ArrowRight);
    }
    for _ in 0..count {
        press(&mut p.h, SHIFT, Key::ArrowRight);
    }
}

#[test]
fn at_l1_14_a_mod_b_on_a_selection_writes_the_stars_and_again_removes_them() {
    let mut p = Page::new("in-a", "one two three\n");
    select(&mut p, 0, 4, 3);
    assert_eq!(selected(&p), "two");
    press(&mut p.h, COMMAND, Key::B);
    assert_eq!(p.body(), "one **two** three\n");
    assert_eq!(selected(&p), "two", "the selection stays on the text");
    press(&mut p.h, COMMAND, Key::B);
    assert_eq!(p.body(), "one two three\n");
    for (mods, key, want) in
        [(COMMAND, Key::I, "one *two* three\n"), (COMMAND | SHIFT, Key::X, "one ~~two~~ three\n"), (COMMAND, Key::E, "one `two` three\n")]
    {
        press(&mut p.h, mods, key);
        assert_eq!(p.body(), want);
        press(&mut p.h, mods, key);
        assert_eq!(p.body(), "one two three\n");
    }
}

#[test]
fn at_l1_14_b_mod_k_opens_a_link_field_and_enter_writes_the_link() {
    let mut p = Page::new("in-b", "see the site now\n");
    select(&mut p, 0, 4, 8);
    press(&mut p.h, COMMAND, Key::K);
    let field = p.h.get_by_role(Role::TextInput);
    assert!(field.is_focused(), "the field takes the focus");
    p.type_text("https://example.com");
    p.key(Key::Enter);
    assert_eq!(p.body(), "see [the site](https://example.com) now\n");
    assert!(p.h.query_by_role(Role::TextInput).is_none(), "the field closes");
    assert!(blocks(&p.h)[0].focused, "the focus is back in the text");
    // The field starts with the link's address, and an empty one removes the link.
    press(&mut p.h, COMMAND, Key::K);
    assert_eq!(p.h.get_by_role(Role::TextInput).accesskit_node().value().as_deref(), Some("https://example.com"));
    press(&mut p.h, COMMAND, Key::A);
    p.key(Key::Backspace);
    p.key(Key::Enter);
    assert_eq!(p.body(), "see the site now\n");
}

#[test]
fn escape_closes_the_link_field_and_a_refused_url_keeps_it_open_and_says_why() {
    let mut p = Page::new("in-esc", "text\n");
    select(&mut p, 0, 0, 4);
    press(&mut p.h, COMMAND, Key::K);
    p.type_text("javascript:x");
    p.key(Key::Enter);
    assert!(p.h.state().status().contains("not allowed"), "{}", p.h.state().status());
    assert!(p.h.query_by_role(Role::TextInput).is_some());
    p.key(Key::Escape);
    assert!(p.h.query_by_role(Role::TextInput).is_none());
    assert_eq!((p.body().as_str(), selected(&p).as_str()), ("text\n", "text"));
}

#[test]
fn pasting_a_url_over_a_selection_links_it_and_copy_and_cut_take_the_selection() {
    let mut p = Page::new("in-paste", "read this\n");
    select(&mut p, 0, 5, 4);
    p.h.event(Event::Paste("https://example.com/a".to_owned()));
    p.h.run();
    assert_eq!(p.body(), "read [this](https://example.com/a)\n");
    select(&mut p, 0, 0, 4);
    p.h.event(Event::Copy);
    p.h.step();
    let copied = p.h.output().platform_output.commands.clone();
    assert!(copied.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "read")), "{copied:?}");
    p.h.event(Event::Cut);
    p.h.run();
    // The file keeps a first space as a character reference (file-format §4.5).
    assert_eq!(p.body(), "&#32;[this](https://example.com/a)\n");
}

#[test]
fn shift_with_home_end_arrows_and_mod_a_select_and_typing_replaces() {
    let mut p = Page::new("in-keys", "alpha beta\n\nnext\n");
    start_of(&mut p, 0);
    press(&mut p.h, SHIFT, Key::End);
    assert_eq!(selected(&p), "alpha beta");
    p.key(Key::ArrowLeft);
    p.key(Key::End);
    press(&mut p.h, SHIFT, Key::Home);
    assert_eq!(selected(&p), "alpha beta");
    // Back towards the anchor shrinks the selection from the end that moves.
    press(&mut p.h, SHIFT, Key::ArrowRight);
    assert_eq!(selected(&p), "lpha beta");
    press(&mut p.h, COMMAND, Key::A);
    assert_eq!(selected(&p), "alpha beta");
    p.type_text("x");
    assert_eq!(texts(&p.h), ["x", "next"]);
}

#[test]
fn a_shift_click_a_drag_and_a_double_click_select() {
    let mut p = Page::new("in-mouse", "alpha beta gamma\n");
    let rect = blocks(&p.h)[0].rect;
    let (left, right) = (pos2(rect.min.x + 2.0, rect.center().y), pos2(rect.max.x - 2.0, rect.center().y));
    p.click_at(left);
    p.h.event(Event::ModifiersChanged(SHIFT));
    p.click_at(right);
    p.h.event(Event::ModifiersChanged(Modifiers::NONE));
    assert_eq!(selected(&p), "alpha beta gamma");
    // A drag from the start to past the end.
    p.key(Key::Home);
    p.h.drag_at(left);
    p.h.step();
    p.h.hover_at(left + vec2(40.0, 0.0));
    p.h.step();
    p.h.hover_at(right);
    p.h.step();
    p.h.drop_at(right);
    p.h.run();
    assert_eq!(selected(&p), "alpha beta gamma");
    // Two clicks on the first word.
    p.key(Key::Home);
    let on_word = left + vec2(12.0, 0.0);
    // Each click in one frame, so the second comes soon enough after the first.
    for _ in 0..2 {
        let button = |pressed| Event::PointerButton { pos: on_word, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        p.h.input_mut().events.extend([Event::PointerMoved(on_word), button(true), button(false)]);
        p.h.step();
    }
    p.h.run();
    assert_eq!(selected(&p), "alpha");
}

#[test]
fn at_l1_14_d_mod_b_at_a_caret_makes_the_word_typed_next_bold() {
    let mut p = Page::new("in-armed", "text \n");
    start_of(&mut p, 0);
    press(&mut p.h, COMMAND, Key::End);
    press(&mut p.h, COMMAND, Key::B);
    p.h.get_by_label("Next typed text: bold");
    press(&mut p.h, COMMAND, Key::I);
    p.h.get_by_label("Next typed text: bold, italic");
    press(&mut p.h, COMMAND, Key::I);
    assert_eq!(p.body(), "text \n", "nothing is written");
    for letter in ["w", "o", "r", "d"] {
        p.type_text(letter);
    }
    assert_eq!(p.body(), "text **word**\n");
    assert!(p.h.query_by_label_contains("Next typed text").is_none());
    // Moved before typing: not bold, and nothing was written by the shortcut.
    press(&mut p.h, COMMAND, Key::Home);
    press(&mut p.h, COMMAND, Key::B);
    p.h.get_by_label("Next typed text: bold");
    p.key(Key::ArrowRight);
    assert!(p.h.query_by_label_contains("Next typed text").is_none());
    assert_eq!(p.body(), "text **word**\n");
    p.type_text("Z");
    assert_eq!(p.body(), "tZext **word**\n");
}

#[test]
fn a_mark_chosen_on_the_empty_line_marks_the_first_text_typed_there() {
    // An empty line to start a paragraph on follows a block shown as source.
    let mut p = Page::new("in-newline", "<div>x</div>\n");
    p.click(1);
    press(&mut p.h, COMMAND, Key::B);
    p.h.get_by_label("Next typed text: bold");
    assert_eq!(p.body(), "<div>x</div>\n");
    p.type_text("new");
    assert_eq!(p.body(), "<div>x</div>\n\n**new**\n");
}

#[test]
fn the_same_address_again_says_that_nothing_was_changed() {
    let mut p = Page::new("in-same", "a [b](https://x.example) c\n");
    select(&mut p, 0, 3, 1);
    press(&mut p.h, COMMAND, Key::K);
    p.key(Key::Enter);
    assert_eq!(p.h.state().status(), "Nothing was changed.");
}

#[test]
fn a_link_field_whose_page_is_left_is_given_up_and_the_selection_is_described() {
    let mut p = Page::new("in-field", "one two\n");
    select(&mut p, 0, 0, 3);
    let node = p.h.get_by_role(Role::Paragraph);
    let said = node.accesskit_node().description().unwrap_or_default();
    assert!(said.contains("Selected: one"), "{said}");
    press(&mut p.h, COMMAND, Key::K);
    let made = p.h.state_mut().run_command("page.create", &serde_json::json!({ "title": "B", "markdown": "other" })).unwrap();
    let other = made["page"].clone();
    p.h.state_mut().run_command("ui.openPage", &serde_json::json!({ "page": other })).unwrap();
    p.h.run();
    assert!(p.h.query_by_role(Role::TextInput).is_none());
}

// Review of US-L1-14 and its missing tests.

#[test]
fn inline_text_colours_have_the_contrast_of_text_on_every_surface_in_both_themes() {
    let mut p = Page::new("in-contrast", "a [link](u)\n");
    for dark in [false, true] {
        p.h.state_mut().set_dark(dark);
        let pairs = p.h.state().inline_contrasts();
        assert!(["link", "gone link", "code"].iter().all(|n| pairs.iter().any(|p| p.0.starts_with(n))), "{pairs:?}");
        for (what, text, surface) in pairs {
            let rgba = |c: egui::Color32| {
                let [r, g, b, _] = c.to_array();
                craft_theme::Rgba::rgb(r, g, b)
            };
            let ratio = craft_theme::contrast_ratio(rgba(text), rgba(surface));
            assert!(ratio >= 4.5, "{what}, dark {dark}: {ratio:.2}");
        }
    }
}

#[test]
fn escape_from_the_link_field_of_a_new_line_leaves_the_file_as_it_was_and_enter_links() {
    let mut p = Page::new("in-new", "```\ncode\n```\n");
    let before = p.body();
    // The empty line after the block kept as written.
    p.click(1);
    press(&mut p.h, COMMAND, Key::K);
    assert!(p.h.query_by_role(Role::TextInput).is_some());
    p.key(Key::Escape);
    assert!(p.h.query_by_role(Role::TextInput).is_none());
    assert_eq!(p.body(), before);
    press(&mut p.h, COMMAND, Key::K);
    p.type_text("javascript:x");
    p.key(Key::Enter);
    assert_eq!(p.body(), before, "a refused address leaves no empty paragraph");
    press(&mut p.h, COMMAND, Key::A);
    p.type_text("https://a.example");
    p.key(Key::Enter);
    assert!(p.body().ends_with("\n\n[https://a.example](https://a.example)\n"), "{}", p.body());
}

#[test]
fn a_url_pasted_over_a_url_in_code_replaces_the_text() {
    let mut p = Page::new("in-code", "`curl http://old`\n");
    select(&mut p, 0, 5, 10);
    assert_eq!(selected(&p), "http://old");
    p.h.event(Event::Paste("https://new.example".to_owned()));
    p.h.run();
    assert_eq!(p.body(), "`curl https://new.example`\n");
}

#[test]
fn a_double_click_takes_the_accents_of_a_word_with_it() {
    let mut p = Page::new("in-accent", "cafe\u{301}s au lait\n");
    let rect = blocks(&p.h)[0].rect;
    double_click(&mut p, pos2(rect.min.x + 14.0, rect.center().y));
    assert_eq!(selected(&p), "cafe\u{301}s");
}

#[test]
fn shift_up_and_down_select_across_a_wrapped_line_and_enter_and_delete_replace_it() {
    let long = "word ".repeat(60);
    let mut p = Page::new("in-wrap", &format!("{}\n", long.trim_end()));
    start_of(&mut p, 0);
    press(&mut p.h, SHIFT, Key::ArrowDown);
    let row = selected(&p);
    assert!(row.len() > 20 && row.len() < long.len() / 2, "one row: {row:?}");
    press(&mut p.h, SHIFT, Key::ArrowDown);
    assert!(selected(&p).len() > row.len() + 20, "two rows");
    press(&mut p.h, SHIFT, Key::ArrowUp);
    assert_eq!(selected(&p), row);
    p.key(Key::Delete);
    assert_eq!(texts(&p.h)[0].len(), long.trim_end().len() - row.len());
    start_of(&mut p, 0);
    press(&mut p.h, SHIFT, Key::ArrowDown);
    let gone = selected(&p).len();
    let left = texts(&p.h)[0].len() - gone;
    p.key(Key::Enter);
    let after = texts(&p.h);
    assert_eq!((after.len(), after[0].as_str(), after[1].len()), (2, "", left), "{after:?}");
}

#[test]
fn a_whole_paragraph_can_be_linked_and_a_selection_in_its_words_changes_that_link() {
    let mut p = Page::new("in-whole", "the report\n");
    start_of(&mut p, 0);
    press(&mut p.h, COMMAND, Key::A);
    p.h.event(Event::Paste("https://a.example/attachments/r.pdf".to_owned()));
    p.h.run();
    assert_eq!(p.body(), "[the report](https://a.example/attachments/r.pdf)\n");
    select(&mut p, 0, 4, 6);
    press(&mut p.h, COMMAND, Key::K);
    assert_eq!(p.h.get_by_role(Role::TextInput).accesskit_node().value().as_deref(), Some("https://a.example/attachments/r.pdf"));
    press(&mut p.h, COMMAND, Key::A);
    p.type_text("https://b.example");
    p.key(Key::Enter);
    assert_eq!(p.body(), "[the report](https://b.example)\n");
}

#[test]
fn a_very_large_block_is_drawn_plain_and_can_still_be_edited() {
    let mut p = Page::new("in-big", &format!("**{}**\n", "a ".repeat(40_000).trim_end()));
    // The block is far taller than the window: click on its first line.
    let rect = blocks(&p.h)[0].rect;
    p.click_at(rect.min + vec2(10.0, 8.0));
    press(&mut p.h, COMMAND, Key::Home);
    p.type_text("x");
    assert!(texts(&p.h)[0].starts_with("x**a "));
}

fn double_click(p: &mut Page, at: egui::Pos2) {
    p.h.hover_at(at);
    // Each click in one frame, so the second comes soon enough after the first.
    for _ in 0..2 {
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        p.h.input_mut().events.extend([Event::PointerMoved(at), button(true), button(false)]);
        p.h.step();
    }
    p.h.run();
}

#[test]
fn a_url_pasted_over_text_that_merely_holds_code_links_it() {
    let mut p = Page::new("in-holds", "see the `ls` command\n");
    start_of(&mut p, 0);
    press(&mut p.h, COMMAND, Key::A);
    p.h.event(Event::Paste("https://a.example".to_owned()));
    p.h.run();
    assert_eq!(p.body(), "[see the `ls` command](https://a.example)\n");
}

#[test]
fn a_url_pasted_over_delimiters_alone_says_that_nothing_changed() {
    let mut p = Page::new("in-nothing", "**a** b\n");
    p.click(0);
    // Signs cannot be selected in the window, but a command can.
    let page = p.id().to_owned();
    let read = p.h.state_mut().run_command("page.get", &serde_json::json!({ "page": page, "format": "blocks" })).unwrap();
    let signs = serde_json::json!({ "page": page, "block": read["blocks"][0]["block"], "from": 0, "to": 2 });
    p.h.state_mut().run_command("select.set", &signs).unwrap();
    p.h.event(Event::Paste("https://a.example".to_owned()));
    p.h.run();
    assert!(p.h.state().status().contains("Nothing was changed"), "{}", p.h.state().status());
    assert_eq!(p.body(), "**a** b\n");
}
