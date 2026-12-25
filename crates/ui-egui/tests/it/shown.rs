//! US-L1-14, gate-2.19: the editor shows the text without its Markdown signs (SPEC §5.1.5). What is
//! painted, crossed with the keys, clicked, typed and told to assistive technology is the text as
//! shown; the file keeps the signs.

use egui::accesskit::{Role, Toggled};
use egui::epaint::Shape;
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::UI_SOURCE_MODE;
use serde_json::json;

use crate::editor::{Page, blocks, texts};
use crate::shell::press;

const SHIFT: Modifiers = Modifiers::SHIFT;
const COMMAND: Modifiers = Modifiers::COMMAND;

const LINE: &str = "a **bold** *it* ~~out~~ `co de` [words](https://example.org) s\\*r\\_ x&nbsp;y **b *c* d** <https://auto.example> é\u{1F4A1}";
const LINE_SHOWN: &str = "a bold it out co de words s*r_ x\u{a0}y b c d https://auto.example é\u{1F4A1}";

fn every_block() -> String {
    format!(
        "# Head **one**\n\n{LINE}\n\n- item **two**\n  1. num *three*\n\n- [ ] todo `four`\n\n> quote ~~five~~\n\n> [!NOTE]\n> call **six**\n\n```rust\nlet x = 1;\n```\n\n---\n\n<details>\n<summary>title **seven**</summary>\n\ninside [eight](https://example.org)\n\n</details>\n\nlast\n"
    )
}

/// Every text painted in the last frame.
fn painted(p: &Page) -> Vec<String> {
    fn texts(shape: &Shape, out: &mut Vec<String>) {
        match shape {
            Shape::Text(t) => out.push(t.galley.text().to_owned()),
            Shape::Vec(all) => all.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    p.h.output().shapes.iter().for_each(|s| texts(&s.shape, &mut out));
    out
}

fn start_of(p: &mut Page, n: usize) {
    // At the end of the row: a click on a link would follow it.
    let rect = blocks(&p.h)[n].rect;
    p.click_at(rect.right_center() - vec2(4.0, 0.0));
    press(&mut p.h, COMMAND, Key::Home);
}

/// The caret in block 0 at shown character `at`, by the arrow keys.
fn caret_at(p: &mut Page, at: usize) {
    start_of(p, 0);
    for _ in 0..at {
        p.key(Key::ArrowRight);
    }
}

fn paragraph_description(p: &Page) -> String {
    p.h.get_by_role(Role::Paragraph).accesskit_node().description().unwrap_or_default()
}

#[test]
fn at_l1_14_e_no_sign_is_shown_wherever_the_caret_is_and_all_are_in_source_mode() {
    let mut p = Page::new("sh-e", &every_block());
    let no_sign = |p: &Page, when: &str| {
        for text in painted(p) {
            for sign in ["**", "*it", "~~", "`", "[", "](", "\\", "&nbsp", "# ", "---", "> ", "<", "summary", "details"] {
                assert!(!text.contains(sign), "{sign:?} is painted {when}: {text:?}");
            }
        }
        assert!(painted(p).iter().any(|t| t == LINE_SHOWN), "{when}: {:?}", painted(p));
    };
    no_sign(&p, "at first");
    p.click(0);
    press(&mut p.h, COMMAND, Key::Home);
    let mut last = 0;
    // Through every place of every block, to the end of the page.
    for step in 0..400 {
        no_sign(&p, &format!("after {step} moves"));
        p.key(Key::ArrowRight);
        last = step;
        if p.h.query_all_by_role(Role::Paragraph).any(|n| n.is_focused() && n.accesskit_node().value().as_deref() == Some("last")) {
            break;
        }
    }
    assert!(last > LINE_SHOWN.chars().count() && last < 399, "the caret went through the page in {last} moves");
    p.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": true })).unwrap();
    p.h.run();
    let source = p.h.get_by_role(Role::MultilineTextInput).accesskit_node().value().unwrap_or_default();
    assert!(source.contains(LINE) && source.contains("# Head **one**"), "{source}");
}

#[test]
fn at_l1_14_f_each_press_moves_by_one_shown_character_and_the_last_letter_takes_the_signs() {
    let mut p = Page::new("sh-f", &format!("{LINE}\n"));
    start_of(&mut p, 0);
    let mut seen = String::new();
    // Shift and Right select one more shown character at a time.
    for c in LINE_SHOWN.chars() {
        press(&mut p.h, SHIFT, Key::ArrowRight);
        seen.push(c);
        let node = p.h.get_by_role(Role::Paragraph);
        assert_eq!(node.accesskit_node().text_selection().map(|r| r.text()).unwrap_or_default(), seen);
    }
    let mut p = Page::new("sh-f2", "a **b** c\n");
    caret_at(&mut p, 3);
    p.key(Key::Backspace);
    assert_eq!(p.body(), "a  c\n");
    p.undo();
    assert_eq!(p.body(), "a **b** c\n");
    caret_at(&mut p, 2);
    p.key(Key::Delete);
    assert_eq!(p.body(), "a  c\n");
}

#[test]
fn at_l1_14_g_typing_closing_signs_hides_them_and_one_undo_gives_the_characters_back() {
    for (typed, seen, written) in [
        ("**word**", "word", "x **word**\n"),
        ("*word*", "word", "x *word*\n"),
        ("~~word~~", "word", "x ~~word~~\n"),
        ("`word`", "word", "x `word`\n"),
        ("[text](https://example.org)", "text", "x [text](https://example.org)\n"),
    ] {
        let mut p = Page::new("sh-g", "x\n");
        p.click(0);
        p.key(Key::End);
        p.type_keys(&format!(" {typed}"));
        assert_eq!((texts(&p.h), p.body().as_str()), (vec![format!("x {seen}")], written), "{typed}");
        p.undo();
        assert_eq!(texts(&p.h), [format!("x {typed}")], "one undo gives {typed} back");
        p.reopen();
        assert_eq!(texts(&p.h), [format!("x {typed}")], "{typed} is plain after a reload: {:?}", p.body());
    }
}

#[test]
fn at_every_border_typing_deleting_and_selecting_change_what_is_shown_by_exactly_that() {
    let mut p = Page::new("sh-sweep", "a**b**`c`[d](https://example.org)\\*&nbsp;**f *g* h**<ab://y>é\n\n**next** one\n");
    let whole = p.body();
    let all: Vec<char> = "abcd*\u{a0}f g hab://yé".chars().collect();
    let say = |a: &[char], mid: &str, b: &[char]| format!("{}{mid}{}", a.iter().collect::<String>(), b.iter().collect::<String>());
    for at in 0..=all.len() {
        let (before, after) = all.split_at(at);
        caret_at(&mut p, at);
        p.type_text("z");
        assert_eq!(texts(&p.h), [say(before, "z", after), "next one".to_owned()], "typed at {at}: {:?}", p.body());
        // The caret is after what was typed.
        p.type_text("w");
        assert_eq!(texts(&p.h)[0], say(before, "zw", after), "typed twice at {at}: {:?}", p.body());
        p.undo();
        assert_eq!(p.body(), whole, "undone at {at}");
        if let Some((_, rest)) = after.split_first() {
            caret_at(&mut p, at);
            p.key(Key::Delete);
            assert_eq!(texts(&p.h)[0], say(before, "", rest), "deleted at {at}: {:?}", p.body());
            p.undo();
            caret_at(&mut p, at + 1);
            p.key(Key::Backspace);
            assert_eq!(texts(&p.h)[0], say(before, "", rest), "backspace at {at}: {:?}", p.body());
            p.undo();
            caret_at(&mut p, at);
            press(&mut p.h, SHIFT, Key::ArrowRight);
            p.type_text("z");
            assert_eq!(texts(&p.h)[0], say(before, "z", rest), "replaced at {at}: {:?}", p.body());
            p.undo();
        }
        assert!(p.body().ends_with("\n\n**next** one\n"));
        assert_eq!(p.body(), whole, "undone at {at}");
    }
}

#[test]
fn a_click_and_a_double_click_land_on_the_text_as_it_is_drawn() {
    let mut p = Page::new("sh-click", "**one** [two](https://example.org/a/long/address) three\n");
    // The right half of the row is empty: the click goes after the last character shown.
    let rect = blocks(&p.h)[0].rect;
    p.click_at(rect.right_center() - vec2(4.0, 0.0));
    p.type_text("!");
    assert_eq!(p.body(), "**one** [two](https://example.org/a/long/address) three!\n");
    // A double click on the first word takes the word, not its signs.
    let at = rect.left_center() + vec2(14.0, 0.0);
    p.h.hover_at(at);
    for _ in 0..2 {
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        p.h.input_mut().events.extend([Event::PointerMoved(at), button(true), button(false)]);
        p.h.step();
    }
    p.h.run();
    p.type_text("1");
    assert_eq!(texts(&p.h), ["1 two three!"]);
}

#[test]
fn a_copy_holds_the_markdown_of_what_is_selected_and_pasting_it_gives_the_format_back() {
    let mut p = Page::new("sh-copy", "a **bold** c\n");
    caret_at(&mut p, 3);
    for _ in 0..2 {
        press(&mut p.h, SHIFT, Key::ArrowRight);
    }
    p.h.event(Event::Copy);
    p.h.step();
    let copied = p.h.output().platform_output.commands.clone();
    assert!(copied.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "**ol**")), "{copied:?}");
    p.key(Key::End);
    p.h.event(Event::Paste(" **ol**".to_owned()));
    p.h.run();
    assert_eq!((texts(&p.h), p.body().as_str()), (vec!["a bold c ol".to_owned()], "a **bold** c **ol**\n"));
}

#[test]
fn the_format_at_the_caret_is_told_and_is_pressed_in_the_menu_of_the_block() {
    let mut p = Page::new("sh-format", "a **bold** `code` [link](https://example.org) z\n");
    for (at, told) in
        [(0, None), (4, Some("Format: bold")), (6, Some("Format: bold")), (9, Some("Format: code")), (11, None), (14, Some("Format: link"))]
    {
        caret_at(&mut p, at);
        let said = paragraph_description(&p);
        assert_eq!(said.split(". ").find(|s| s.starts_with("Format")), told, "at {at}: {said}");
        assert_eq!(p.h.query_by_label_contains("Format: ").is_some(), told.is_some(), "the status line, at {at}");
    }
    let pressed = |p: &Page, name: &str| p.h.get_by_role_and_label(Role::Button, name).accesskit_node().toggled() == Some(Toggled::True);
    caret_at(&mut p, 4);
    press(&mut p.h, COMMAND | SHIFT, Key::Enter);
    assert_eq!(["Bold", "Italic", "Strikethrough", "Code"].map(|n| pressed(&p, n)), [true, false, false, false]);
    // Bold is the first and has the focus: Enter turns it off for what is typed next.
    p.key(Key::Enter);
    assert!(blocks(&p.h)[0].focused, "the focus is back in the text");
    p.h.get_by_label("Next typed text: no bold");
    // On a selection it applies at once.
    caret_at(&mut p, 0);
    press(&mut p.h, SHIFT, Key::ArrowRight);
    press(&mut p.h, COMMAND | SHIFT, Key::Enter);
    assert!(!pressed(&p, "Bold"));
    p.key(Key::Enter);
    assert!(p.body().starts_with("**a bold**") || p.body().starts_with("**a** **bold**"), "{}", p.body());
}

#[test]
fn a_menu_opened_after_a_format_replaces_only_what_was_typed() {
    let mut p = Page::new("sh-slash", "**bold**\n");
    p.click(0);
    press(&mut p.h, COMMAND, Key::End);
    p.type_keys(" /quo");
    p.key(Key::Enter);
    assert_eq!(texts(&p.h)[0], "bold ", "{:?}", p.body());
    assert!(p.body().starts_with("**bold**"), "{:?}", p.body());
}

#[test]
fn a_block_too_long_to_be_read_shows_its_signs_and_says_so() {
    let p = Page::new("sh-long", &format!("**a** {}\n", "word ".repeat(8_000).trim_end()));
    assert!(texts(&p.h)[0].starts_with("**a** word"));
    assert!(paragraph_description(&p).contains("it is shown with its Markdown signs"), "{}", paragraph_description(&p));
}

#[test]
fn a_link_without_words_is_not_hidden() {
    let p = Page::new("sh-empty", "a [](https://example.org) b\n\n[](https://example.org)\n");
    assert_eq!(texts(&p.h), ["a [](https://example.org) b", "[](https://example.org)"]);
}
