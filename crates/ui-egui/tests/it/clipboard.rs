//! US-L1-23 in the window: several blocks chosen with the keys and the pointer, copied, cut, moved
//! and deleted, and Markdown, HTML and text pasted as blocks.
use std::sync::{Arc, Mutex};

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::RichClipboard;

use crate::editor::{Page, blocks, texts};
use crate::shell::press;

const MOD: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;

/// The clipboard as another program would see it: its HTML and its text.
type Held = Arc<Mutex<(Option<String>, String)>>;

struct Fake(Held);

impl RichClipboard for Fake {
    fn html(&mut self) -> Option<String> {
        self.0.lock().unwrap().0.clone()
    }
    fn text(&mut self) -> Option<String> {
        Some(self.0.lock().unwrap().1.clone())
    }
    fn put(&mut self, html: &str, text: &str) -> bool {
        *self.0.lock().unwrap() = (Some(html.to_owned()), text.to_owned());
        true
    }
}

fn with_clipboard(p: &mut Page) -> Held {
    let held = Held::default();
    p.h.state_mut().set_clipboard(Box::new(Fake(Arc::clone(&held))));
    held
}

/// Mod+V: egui gives the text, the window looks for the HTML itself.
fn paste(p: &mut Page, held: &Held) {
    let text = held.lock().unwrap().1.clone();
    p.h.event(Event::Paste(text));
    p.h.run();
}

fn event(p: &mut Page, e: Event) {
    p.h.event(e);
    p.h.run();
}

fn status(p: &Page) -> String {
    p.h.state().status().to_owned()
}

/// Escape out of the text of block `n`, then its block and `more` under it.
fn pick(p: &mut Page, n: usize, more: usize) {
    p.click(n);
    p.key(Key::Escape);
    p.key(Key::ArrowDown);
    for _ in 0..more {
        press(&mut p.h, SHIFT, Key::ArrowDown);
    }
}

#[test]
fn at_l1_23_a_blocks_chosen_with_the_keys_are_copied_as_markdown_with_html_beside_it() {
    let mut p = Page::new("cb-copy", "# One\n\ntwo **b**\n\n- three\n\nfour\n");
    let held = with_clipboard(&mut p);
    pick(&mut p, 0, 0);
    assert_eq!(status(&p), "1 block selected. Heading 1: One");
    press(&mut p.h, SHIFT, Key::ArrowDown);
    press(&mut p.h, SHIFT, Key::ArrowDown);
    assert_eq!(status(&p), "3 blocks selected. List item: three");
    event(&mut p, Event::Copy);
    let (html, text) = held.lock().unwrap().clone();
    assert_eq!(text, "# One\n\ntwo **b**\n\n- three");
    assert!(html.unwrap().contains("<strong>b</strong>"));
    assert_eq!(status(&p), "3 blocks copied");
    // The app's own copy comes back from its Markdown.
    let last = blocks(&p.h).len() - 1;
    p.click(last);
    p.key(Key::End);
    paste(&mut p, &held);
    assert_eq!(p.body(), "# One\n\ntwo **b**\n\n- three\n\nfour\n\n# One\n\ntwo **b**\n\n- three\n");
    p.type_text("!");
    assert!(p.body().ends_with("- three!\n"), "the caret is at the end of what was pasted: {}", p.body());
}

#[test]
fn chosen_blocks_are_cut_deleted_and_moved_each_as_one_undo_step() {
    let body = "a\n\nb\n\nc\n\nd\n";
    let mut p = Page::new("cb-many", body);
    let held = with_clipboard(&mut p);
    pick(&mut p, 1, 1);
    press(&mut p.h, MOD | SHIFT, Key::ArrowUp);
    assert_eq!(p.body(), "b\n\nc\n\na\n\nd\n");
    press(&mut p.h, MOD | SHIFT, Key::ArrowDown);
    press(&mut p.h, MOD | SHIFT, Key::ArrowDown);
    assert_eq!(p.body(), "a\n\nd\n\nb\n\nc\n");
    press(&mut p.h, MOD | SHIFT, Key::ArrowDown);
    assert!(status(&p).contains("already last"), "{}", status(&p));
    for _ in 0..3 {
        p.undo();
    }
    assert_eq!(p.body(), body);
    pick(&mut p, 1, 1);
    event(&mut p, Event::Cut);
    assert_eq!((p.body().as_str(), held.lock().unwrap().1.as_str()), ("a\n\nd\n", "b\n\nc"));
    p.type_text("!");
    assert_eq!(p.body(), "a\n\n!d\n", "the caret goes on after them");
    p.undo();
    p.undo();
    assert_eq!(p.body(), body);
    pick(&mut p, 0, 3);
    p.key(Key::Delete);
    assert_eq!(p.body(), "");
    p.undo();
    assert_eq!(p.body(), body);
}

#[test]
fn escape_and_a_click_give_the_choice_up_and_enter_goes_into_it() {
    let mut p = Page::new("cb-leave", "a\n\nb\n\nc\n");
    pick(&mut p, 0, 1);
    p.key(Key::Escape);
    assert_eq!(status(&p), "No block selected");
    p.key(Key::Delete);
    assert_eq!(p.body(), "a\n\nb\n\nc\n");
    pick(&mut p, 1, 0);
    p.key(Key::Enter);
    p.type_text("x");
    assert_eq!(p.body(), "a\n\nbx\n\nc\n");
    pick(&mut p, 0, 1);
    p.click(2);
    p.key(Key::Delete);
    p.key(Key::Backspace);
    assert_eq!(p.body().matches('\n').count(), 5, "keys act on the text again: {}", p.body());
}

#[test]
fn a_shift_click_in_another_block_chooses_the_blocks_between() {
    let mut p = Page::new("cb-shift", "a\n\n---\n\nb\n\nc\n");
    p.click(0);
    let at = blocks(&p.h)[1].rect.center();
    event(&mut p, Event::ModifiersChanged(SHIFT));
    p.click_at(at);
    event(&mut p, Event::ModifiersChanged(Modifiers::NONE));
    assert_eq!(status(&p), "3 blocks selected. Paragraph: b");
    p.key(Key::Delete);
    assert_eq!(p.body(), "c\n");
}

#[test]
fn at_l1_23_b_html_from_a_browser_becomes_blocks() {
    let mut p = Page::new("cb-html", "start end\n");
    let held = with_clipboard(&mut p);
    let html = "<meta charset='utf-8'><h2>Plan</h2><p>Go to <a href=\"https://example.org\">the <b>port</b></a></p><ul><li>one</li><li>two</li></ul>";
    *held.lock().unwrap() = (Some(html.to_owned()), "Plan\nGo to the port\none\ntwo".to_owned());
    // In the middle of a paragraph: it is split.
    p.click(0);
    press(&mut p.h, MOD, Key::Home);
    for _ in 0..6 {
        p.key(Key::ArrowRight);
    }
    paste(&mut p, &held);
    assert_eq!(
        p.body(),
        "start&#32;\n\n## Plan\n\nGo to [the **port**](https://example.org)\n\n- one\n- two\n\nend\n"
            .replace("&#32;", &p.body()["start".len()..p.body().find("\n").unwrap()])
    );
    p.undo();
    assert_eq!(p.body(), "start end\n", "one undo step");
    // A few words of a page go in at the caret, with their format.
    *held.lock().unwrap() = (Some("<span>so <i>good</i></span>".to_owned()), "so good".to_owned());
    paste(&mut p, &held);
    assert_eq!(p.body(), "start so *good*end\n");
}

#[test]
fn text_pasted_without_its_format_stays_as_it_is() {
    let mut p = Page::new("cb-plain", "a\n");
    let held = with_clipboard(&mut p);
    *held.lock().unwrap() = (Some("<b>*x*</b>".to_owned()), "*x* # y".to_owned());
    p.click(0);
    p.key(Key::End);
    press(&mut p.h, MOD | SHIFT, Key::V);
    assert_eq!(texts(&p.h), ["a*x* # y"]);
    *held.lock().unwrap() = (None, "# one\n\n- two".to_owned());
    press(&mut p.h, MOD | SHIFT, Key::V);
    assert_eq!(texts(&p.h), ["a*x* # y", "# one", "- two"], "{}", p.body());
}

#[test]
fn several_lines_go_into_code_and_cells_as_text_and_into_an_empty_line_as_blocks() {
    let mut p = Page::new("cb-code", "```\nab\n```\n\n| h | i |\n| --- | --- |\n| c | d |\n\n&nbsp;\n");
    let lines = "- x\r\n- **y**\r\n";
    p.click(0);
    press(&mut p.h, MOD, Key::Home);
    event(&mut p, Event::Paste(lines.to_owned()));
    assert!(p.body().starts_with("```\n- x\n- **y**\nab\n```\n"), "{}", p.body());
    let cell = p.h.query_all_by_role(Role::Cell).next().unwrap().rect().center();
    p.click_at(cell);
    press(&mut p.h, MOD, Key::A);
    event(&mut p, Event::Paste("one\ntwo\n".to_owned()));
    assert!(p.body().contains("| one two | d |"), "{}", p.body());
    let empty = blocks(&p.h).len() - 1;
    p.click(empty);
    press(&mut p.h, MOD, Key::Home);
    p.key(Key::Delete);
    event(&mut p, Event::Paste(lines.to_owned()));
    assert!(p.body().ends_with("|\n\n- x\n- **y**\n"), "{}", p.body());
}

#[test]
fn a_copy_without_a_selection_takes_the_block_and_the_choice_is_told() {
    let mut p = Page::new("cb-one", "a\n\n---\n\nb\n");
    let held = with_clipboard(&mut p);
    p.click(0);
    event(&mut p, Event::Copy);
    assert_eq!(held.lock().unwrap().1, "a");
    p.key(Key::ArrowDown);
    event(&mut p, Event::Cut);
    assert_eq!((held.lock().unwrap().1.as_str(), p.body().as_str()), ("---", "a\n\nb\n"));
    paste(&mut p, &held);
    assert_eq!(p.body().matches("---").count(), 1, "{}", p.body());
    pick(&mut p, 0, 0);
    let said = p.h.get_by_label("1 block selected. Paragraph: a");
    assert_eq!(said.accesskit_node().live(), egui::accesskit::Live::Polite);
}
