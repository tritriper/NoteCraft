//! US-L1-09 in the window: opening a link, broken links and their menu, "Linked from", and the
//! page picker, driven by events and read back from the files.

use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_engine::{Actor, IndexStatus, Registry, Session};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE};
use serde_json::{Value, json};

use crate::editor::{blocks, texts};
use crate::shell::{Scratch, harness_sized, open, press, registry};

type H = Harness<'static, NotecraftApp>;

struct Made {
    id: String,
    /// The link destination from a page at the root.
    dest: String,
    file: PathBuf,
}

impl Made {
    fn text(&self) -> String {
        std::fs::read_to_string(&self.file).unwrap()
    }

    fn body(&self) -> String {
        self.text().split_once("\n---\n").unwrap().1.trim_start_matches('\n').to_owned()
    }
}

/// A workspace made as the command line makes it.
struct Ws {
    _scratch: Scratch,
    project: PathBuf,
    s: Session,
}

impl Ws {
    fn new(tag: &str) -> Ws {
        let scratch = Scratch::new(&format!("lk-{tag}"));
        let project = scratch.0.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut ws = Ws { _scratch: scratch, project, s: Session::new(Registry::builtin()) };
        ws.run("workspace.create", json!({ "path": ws.project.to_str().unwrap() }));
        ws
    }

    fn run(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &Actor::cli(None)).unwrap_or_else(|e| panic!("{id}: {e:?}"))
    }

    fn page(&mut self, title: &str, markdown: &str) -> Made {
        let r = self.run("page.create", json!({ "title": title, "markdown": markdown }));
        let path = r["path"].as_str().unwrap();
        let file = self.project.join("notecraft").join(path);
        Made { id: r["page"].as_str().unwrap().to_owned(), dest: path.strip_prefix("pages/").unwrap().to_owned(), file }
    }

    /// Closes the workspace and opens it in a window showing `page`.
    fn window(&mut self, page: &Made) -> H {
        self.run("workspace.close", json!({}));
        window(&self.project, &page.id)
    }
}

fn window(project: &Path, page: &str) -> H {
    let mut app = NotecraftApp::new(registry());
    open(&mut app, project);
    app.run_command(UI_OPEN_PAGE, &json!({ "page": page })).unwrap();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    settle(&mut h);
    h
}

/// Waits for the index, which the window builds off its own thread.
fn settle(h: &mut H) {
    for _ in 0..2_000 {
        h.step();
        if h.state().session().index_status() == IndexStatus::Ready {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    h.run();
}

fn type_text(h: &mut H, text: &str) {
    h.event(Event::Text(text.to_owned()));
    h.run();
}

fn key(h: &mut H, key: Key) {
    press(h, Modifiers::NONE, key);
}

/// Puts the caret at the end of block `n`.
fn at_end(h: &mut H, n: usize) {
    let rect = blocks(h)[n].rect;
    h.hover_at(rect.center());
    h.drag_at(rect.center());
    h.drop_at(rect.center());
    h.run();
    press(h, Modifiers::COMMAND, Key::End);
}

fn click_link(h: &mut H, words: &str) {
    h.get_by_role_and_label(Role::Link, words).click();
    h.run();
}

fn described(h: &H, words: &str) -> String {
    h.get_by_role_and_label(Role::Link, words).accesskit_node().description().unwrap_or_default()
}

fn title(h: &H) -> String {
    h.state().open_page_title().unwrap_or_default()
}

#[test]
fn at_l1_09_a_a_page_lists_what_links_to_it_and_opens_it() {
    let mut ws = Ws::new("a");
    let b = ws.page("Harbour", "about\n");
    ws.page("Script", &format!("shoot at [Harbour]({}) at dawn\n", b.dest));
    let mut h = ws.window(&b);
    h.get_by_label("Linked from");
    h.get_by_label("shoot at Harbour at dawn");
    h.get_by_role_and_label(Role::Button, "Script").click();
    h.run();
    assert_eq!(title(&h), "Script");
    assert!(h.query_by_label("Linked from").is_none(), "nothing links to Script");
}

#[test]
fn at_l1_09_b_a_renamed_page_shows_its_new_title_in_the_mention_which_still_opens_it() {
    let mut ws = Ws::new("b");
    let b = ws.page("Harbour", "about\n");
    let a = ws.page("Script", &format!("see [Harbour]({})\n", b.dest));
    let mut h = ws.window(&a);
    h.state_mut().run_command("page.rename", &json!({ "page": b.id, "title": "Port" })).unwrap();
    h.run();
    assert_eq!(a.body(), format!("see [Port]({})\n", b.dest));
    click_link(&mut h, "Port");
    assert_eq!(title(&h), "Port");
}

#[test]
fn at_l1_09_c_a_broken_link_says_so_and_its_menu_points_it_elsewhere_or_removes_it() {
    let mut ws = Ws::new("c");
    let b = ws.page("Harbour", "about\n");
    let c = ws.page("Quay", "stone\n");
    let a = ws.page("Script", &format!("see [Harbour]({d}) and [again]({d})\n", d = b.dest));
    ws.run("page.trash", json!({ "page": b.id }));
    let mut h = ws.window(&a);
    assert!(described(&h, "Harbour").contains("In trash"), "{}", described(&h, "Harbour"));
    h.state_mut().run_command("page.delete", &json!({ "page": b.id })).unwrap();
    h.run();
    assert!(described(&h, "Harbour").contains("Linked page not found"), "{}", described(&h, "Harbour"));
    assert!(blocks(&h)[0].rect.width() > 0.0);
    click_link(&mut h, "Harbour");
    assert_eq!(title(&h), "Script", "a broken link opens nothing");
    h.get_by_role_and_label(Role::Button, "Link to another page…").click();
    h.run();
    type_text(&mut h, "qua");
    key(&mut h, Key::Enter);
    assert_eq!(a.body(), format!("see [Harbour]({}) and [again]({})\n", c.dest, b.dest));
    assert!(!described(&h, "Harbour").contains("not found"));
    click_link(&mut h, "again");
    h.get_by_role_and_label(Role::Button, "Remove link").click();
    h.run();
    assert_eq!(a.body(), format!("see [Harbour]({}) and again\n", c.dest));
}

#[test]
fn at_l1_09_d_a_click_on_a_link_with_a_stale_path_opens_the_page() {
    let mut ws = Ws::new("d");
    let b = ws.page("Harbour", "about\n");
    let short = b.dest.rsplit('-').next().unwrap();
    let a = ws.page("Script", &format!("[there](gone/old-{short}) then more words\n"));
    let mut h = ws.window(&a);
    click_link(&mut h, "there");
    assert_eq!(title(&h), "Harbour");
}

#[test]
fn alt_enter_opens_the_menu_of_the_link_at_the_caret_by_keyboard() {
    let mut ws = Ws::new("keys");
    let b = ws.page("Harbour", "about\n");
    let a = ws.page("Script", &format!("[Harbour]({})\n", b.dest));
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    press(&mut h, Modifiers::COMMAND, Key::Home);
    key(&mut h, Key::ArrowRight);
    press(&mut h, Modifiers::ALT, Key::Enter);
    let open_it = h.get_by_role_and_label(Role::Button, "Open page");
    assert!(open_it.is_focused(), "the menu takes the focus");
    key(&mut h, Key::Escape);
    assert!(h.query_by_role_and_label(Role::Button, "Open page").is_none());
    assert!(blocks(&h)[0].focused, "the focus is back in the text");
    press(&mut h, Modifiers::ALT, Key::Enter);
    key(&mut h, Key::Enter);
    assert_eq!(title(&h), "Harbour");
    assert_eq!(a.body(), format!("[Harbour]({})\n", b.dest), "nothing was typed into the page");
}

#[test]
fn at_and_two_brackets_open_the_picker_and_escape_leaves_what_was_typed() {
    for trigger in ["@", "[["] {
        let mut ws = Ws::new(if trigger == "@" { "at" } else { "brackets" });
        let b = ws.page("Harbour", "about\n");
        ws.page("Quay", "stone\n");
        let a = ws.page("Script", "see\n");
        let mut h = ws.window(&a);
        at_end(&mut h, 0);
        type_text(&mut h, " ");
        for c in trigger.chars() {
            type_text(&mut h, &c.to_string());
        }
        type_text(&mut h, "harb");
        key(&mut h, Key::Enter);
        assert_eq!(a.body(), format!("see [Harbour]({})\n", b.dest), "{trigger}");
        type_text(&mut h, "!");
        assert_eq!(a.body(), format!("see [Harbour]({})!\n", b.dest), "the caret is after the mention");
        type_text(&mut h, " ");
        for c in trigger.chars() {
            type_text(&mut h, &c.to_string());
        }
        key(&mut h, Key::Escape);
        type_text(&mut h, "x");
        assert_eq!(texts(&h), [format!("see Harbour! {trigger}x")], "{trigger}");
        assert_eq!(a.body(), format!("see [Harbour]({})! {trigger}x\n", b.dest));
    }
}

#[test]
fn an_address_typed_with_an_at_sign_opens_no_picker() {
    let mut ws = Ws::new("mail");
    let a = ws.page("Script", "me\n");
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    type_text(&mut h, "@");
    type_text(&mut h, "home");
    assert_eq!(a.body(), "me@home\n");
}

#[test]
fn mod_k_finds_a_page_by_its_title_and_links_the_selection_to_it() {
    let mut ws = Ws::new("modk");
    let b = ws.page("Harbour", "about\n");
    ws.page("Quay", "stone\n");
    let a = ws.page("Script", "go there\n");
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    for _ in 0..5 {
        press(&mut h, Modifiers::SHIFT, Key::ArrowLeft);
    }
    press(&mut h, Modifiers::COMMAND, Key::K);
    type_text(&mut h, "harb");
    key(&mut h, Key::Enter);
    assert_eq!(a.body(), format!("go [there]({})\n", b.dest));
    click_link(&mut h, "there");
    assert_eq!(title(&h), "Harbour");
}

#[test]
fn hostile_links_on_a_page_are_drawn_and_followed_without_failing() {
    let mut ws = Ws::new("hostile");
    let a =
        ws.page("Script", &format!("[x](../../../../etc/passwd) [y](%ZZ.md) [z](<>) [w]({}.md) {}\n", "a/".repeat(3_000), "[a](b.md) ".repeat(500)));
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    press(&mut h, Modifiers::ALT, Key::Enter);
    type_text(&mut h, "@[[");
    key(&mut h, Key::Escape);
    assert_eq!(title(&h), "Script");
}

#[test]
fn no_picker_opens_inside_a_link_or_inline_code_and_the_link_stays() {
    for (body, rights) in [("[meet here](https://example.org)\n", 5), ("`a b` end\n", 2)] {
        for trigger in ["@", "[["] {
            let mut ws = Ws::new(&format!("inside-{rights}-{}", trigger.len()));
            ws.page("Harbour", "about\n");
            let a = ws.page("Script", body);
            let mut h = ws.window(&a);
            at_end(&mut h, 0);
            press(&mut h, Modifiers::COMMAND, Key::Home);
            for _ in 0..rights {
                key(&mut h, Key::ArrowRight);
            }
            for c in trigger.chars() {
                type_text(&mut h, &c.to_string());
            }
            assert!(h.query_by_role(Role::TextInput).is_none(), "{body} {trigger}");
            let mut want = body.to_owned();
            // Brackets in the words of a link are escaped, or they would read as its own.
            want.insert_str(rights + 1, if body.starts_with('[') && trigger == "[[" { "\\[\\[" } else { trigger });
            assert_eq!(a.body(), want, "nothing but the typed characters changed");
        }
    }
}

#[test]
fn a_page_taken_after_the_text_changed_changes_nothing_and_says_so() {
    let mut ws = Ws::new("moved");
    ws.page("Harbour", "about\n");
    let a = ws.page("Script", "see\n");
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    type_text(&mut h, " ");
    type_text(&mut h, "@");
    let block = h.state_mut().run_command("page.get", &json!({ "page": a.id, "format": "blocks" })).unwrap()["blocks"][0]["block"].clone();
    h.state_mut().run_command("block.setText", &json!({ "page": a.id, "block": block, "markdown": "other words here" })).unwrap();
    h.run();
    key(&mut h, Key::Enter);
    assert_eq!(a.body(), "other words here\n");
    assert!(h.state().status().contains("changed"), "{}", h.state().status());
    assert!(h.query_by_role(Role::TextInput).is_none(), "the picker closes");
}

#[test]
fn while_another_workspace_is_indexed_nothing_of_the_last_one_is_shown() {
    let mut first = Ws::new("first");
    let b = first.page("Harbour", "about\n");
    first.page("Script", &format!("[Harbour]({})\n", b.dest));
    let mut second = Ws::new("second");
    let c = second.page("Elsewhere", "x\n");
    second.run("workspace.close", json!({}));
    std::fs::write(second.project.join("notecraft/pages/big.md"), "slow words here\n\n".repeat(500_000)).unwrap();
    let mut h = first.window(&b);
    h.get_by_role_and_label(Role::Button, "Script");
    h.state_mut().run_command("workspace.open", &json!({ "path": second.project.to_str().unwrap() })).unwrap();
    h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": c.id })).unwrap();
    h.step();
    h.step();
    assert_eq!(h.state().session().index_status(), IndexStatus::Building);
    assert!(h.query_by_role_and_label(Role::Button, "Script").is_none());
    assert!(h.query_by_label_contains("being indexed").is_some());
}

#[test]
fn in_a_read_only_workspace_a_link_is_followed_by_keyboard() {
    let mut ws = Ws::new("ro");
    let b = ws.page("Harbour", "about\n");
    let a = ws.page("Script", &format!("see [Harbour]({})\n", b.dest));
    ws.run("workspace.close", json!({}));
    let mut app = NotecraftApp::new(registry());
    app.run_command("workspace.open", &json!({ "path": ws.project.to_str().unwrap(), "readOnly": true })).unwrap();
    app.run_command(UI_OPEN_PAGE, &json!({ "page": a.id })).unwrap();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    settle(&mut h);
    for _ in 0..20 {
        if h.get_by_role_and_label(Role::Link, "Harbour").is_focused() {
            break;
        }
        key(&mut h, Key::Tab);
    }
    assert!(h.get_by_role_and_label(Role::Link, "Harbour").is_focused(), "Tab reaches the link");
    key(&mut h, Key::Enter);
    assert_eq!(title(&h), "Harbour");
}

#[test]
fn a_trashed_link_says_so_in_words_and_the_link_menu_needs_the_page_in_sight() {
    let mut ws = Ws::new("trashed");
    let b = ws.page("Harbour", "about\n");
    let a = ws.page("Script", &format!("[Harbour]({})\n", b.dest));
    ws.run("page.trash", json!({ "page": b.id }));
    let mut h = ws.window(&a);
    h.get_by_label("In trash");
    at_end(&mut h, 0);
    press(&mut h, Modifiers::COMMAND, Key::Home);
    key(&mut h, Key::ArrowRight);
    for (id, on, off) in [("ui.trash", json!({}), json!({ "show": false })), ("ui.sourceMode", json!({ "on": true }), json!({ "on": false }))] {
        h.state_mut().run_command(id, &on).unwrap();
        h.run();
        assert!(h.state_mut().run_command("ui.linkMenu", &json!({})).is_err(), "{id}: nothing can be shown");
        h.state_mut().run_command(id, &off).unwrap();
        h.run();
        assert!(h.query_by_role_and_label(Role::Button, "Remove link").is_none(), "{id}");
    }
    assert!(h.state_mut().run_command("ui.linkMenu", &json!({})).is_ok());
}

#[test]
fn the_link_field_closes_with_its_page_and_an_address_stays_an_address() {
    let mut ws = Ws::new("field");
    let b = ws.page("Harbour org", "about\n");
    let a = ws.page("Script", "go there\n");
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    press(&mut h, Modifiers::COMMAND, Key::K);
    h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": b.id })).unwrap();
    h.run();
    assert!(h.query_by_role(Role::TextInput).is_none(), "the field is gone with its page");
    h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": a.id })).unwrap();
    h.run();
    at_end(&mut h, 0);
    for _ in 0..5 {
        press(&mut h, Modifiers::SHIFT, Key::ArrowLeft);
    }
    press(&mut h, Modifiers::COMMAND, Key::K);
    type_text(&mut h, "harbour.org");
    key(&mut h, Key::Enter);
    assert_eq!(a.body(), "go [there](harbour.org)\n");
    // The page is the explicit choice.
    at_end(&mut h, 0);
    type_text(&mut h, " ");
    press(&mut h, Modifiers::COMMAND, Key::K);
    type_text(&mut h, "harbour.org");
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Enter);
    assert!(a.body().contains(&format!("[Harbour org]({})", b.dest)), "{}", a.body());
}

/// The words at the end of the row stand beside the text, not on it.
#[test]
fn the_mark_of_a_trashed_link_leaves_room_for_the_text() {
    let mut ws = Ws::new("room");
    let b = ws.page("Harbour", "about\n");
    let a = ws.page("Script", &format!("[Harbour]({}) {}\n", b.dest, "words that go on ".repeat(20)));
    ws.run("page.trash", json!({ "page": b.id }));
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    let mark = h.get_by_label("In trash").rect();
    let runs: Vec<_> = h.get_all_by_role(Role::TextRun).map(|n| n.rect()).collect();
    assert!(runs.len() > 1, "the text wraps");
    assert!(runs.iter().all(|r| r.max.x <= mark.min.x), "{mark:?} {runs:?}");
}

/// What another client reads or writes elsewhere leaves an open field alone and is seen here.
#[test]
fn commands_of_another_client_keep_the_link_field_and_refresh_linked_from() {
    let mut ws = Ws::new("client");
    let b = ws.page("Other", "nothing yet\n");
    let a = ws.page("Script", "go there\n");
    let mut h = ws.window(&a);
    settle(&mut h);
    at_end(&mut h, 0);
    press(&mut h, Modifiers::COMMAND, Key::K);
    h.state_mut().run_as("workspace.info", &json!({}), &Actor::cli(None)).unwrap();
    h.run();
    assert!(h.query_by_role(Role::TextInput).is_some(), "the field is still open");
    key(&mut h, Key::Escape);

    let blocks = h.state_mut().run_as("page.get", &json!({ "page": b.id, "format": "blocks" }), &Actor::cli(None)).unwrap();
    let edit = json!({ "page": b.id, "block": blocks["blocks"][0]["block"], "markdown": format!("see [Script]({})", a.dest) });
    h.state_mut().run_as("block.setText", &edit, &Actor::cli(None)).unwrap();
    settle(&mut h);
    assert!(h.query_by_role_and_label(Role::Button, "Other").is_some(), "Linked from lists the page just edited");
}

/// What the window asked the system over the next frames: addresses to open, texts to copy.
fn asked(h: &mut H) -> (Vec<String>, Vec<String>) {
    let (mut opened, mut copied) = (Vec::new(), Vec::new());
    for _ in 0..4 {
        h.step();
        for command in &h.output().platform_output.commands {
            match command {
                egui::OutputCommand::OpenUrl(open) => opened.push(open.url.clone()),
                egui::OutputCommand::CopyText(text) => copied.push(text.clone()),
                _ => {}
            }
        }
    }
    h.run();
    (opened, copied)
}

fn press_button(h: &mut H, label: &str) -> (Vec<String>, Vec<String>) {
    h.get_by_role_and_label(Role::Button, label).click();
    asked(h)
}

#[test]
fn web_and_mail_links_open_on_a_click_and_another_scheme_asks_first() {
    let mut ws = Ws::new("web");
    let a = ws.page("Script", "[site](https://a.example/x) [mail](mailto:a@b.example) <https://auto.example> [call](tel:+3312)\n");
    let mut h = ws.window(&a);
    for (words, url) in [("site", "https://a.example/x"), ("mail", "mailto:a@b.example"), ("https://auto.example", "https://auto.example/")] {
        h.get_by_role_and_label(Role::Link, words).click();
        assert_eq!(asked(&mut h).0, [url], "{words}");
    }
    h.get_by_role_and_label(Role::Link, "call").click();
    assert!(asked(&mut h).0.is_empty(), "asked first");
    h.get_by_label("Open this address?");
    h.get_by_label("tel:+3312");
    assert!(h.get_by_role_and_label(Role::Button, "Cancel").is_focused());
    assert!(press_button(&mut h, "Cancel").0.is_empty());
    assert!(h.query_by_label("Open this address?").is_none());
    h.get_by_role_and_label(Role::Link, "call").click();
    h.run();
    assert_eq!(press_button(&mut h, "Open address").0, ["tel:+3312"]);
}

#[test]
fn at_l1_09_f_a_click_on_a_javascript_or_file_link_opens_nothing_and_leaves_the_file() {
    let mut ws = Ws::new("never");
    let a =
        ws.page("Script", "[run](javascript:alert) [disk](file:///etc/passwd) [sly](&#106;avascript:x) [pct](%6Aavascript:x) <data:text/plain,x>\n");
    let before = a.text();
    let mut h = ws.window(&a);
    for words in ["run", "disk", "sly", "pct", "data:text/plain,x"] {
        assert!(described(&h, words).contains("never opened"), "{words}: {}", described(&h, words));
        h.get_by_role_and_label(Role::Link, words).click();
        let (opened, _) = asked(&mut h);
        assert!(opened.is_empty(), "{words}: {opened:?}");
        assert!(h.state().status().contains("never opened"), "{}", h.state().status());
    }
    assert_eq!(a.text(), before);
}

#[test]
fn the_menu_of_a_web_link_opens_edits_copies_and_removes_it() {
    let mut ws = Ws::new("menu");
    let a = ws.page("Script", "[site](https://a.example) end\n");
    let mut h = ws.window(&a);
    let menu = |h: &mut H| {
        at_end(h, 0);
        press(h, Modifiers::COMMAND, Key::Home);
        key(h, Key::ArrowRight);
        key(h, Key::ArrowRight);
        press(h, Modifiers::ALT, Key::Enter);
    };
    menu(&mut h);
    assert!(h.get_by_role_and_label(Role::Button, "Open address").is_focused());
    assert_eq!(press_button(&mut h, "Open address").0, ["https://a.example/"]);
    menu(&mut h);
    assert_eq!(press_button(&mut h, "Copy address").1, ["https://a.example"]);
    menu(&mut h);
    press_button(&mut h, "Edit link");
    assert_eq!(h.get_by_role(Role::TextInput).accesskit_node().value().as_deref(), Some("https://a.example"));
    key(&mut h, Key::Escape);
    menu(&mut h);
    press_button(&mut h, "Remove link");
    assert_eq!(a.body(), "site end\n");
}

#[test]
fn a_refused_mention_cannot_be_redone() {
    let mut ws = Ws::new("refused");
    ws.page("Harbour", "about\n");
    let a = ws.page("Script", "__note__\n");
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    for _ in 0..2 {
        key(&mut h, Key::ArrowLeft);
    }
    type_text(&mut h, " ");
    type_text(&mut h, "@");
    let before = a.text();
    type_text(&mut h, "harb");
    key(&mut h, Key::Enter);
    assert!(h.state().status().contains("cannot be written"), "{}", h.state().status());
    assert_eq!(a.text(), before);
    assert!(h.state_mut().run_command("edit.redo", &json!({})).is_err(), "nothing to redo");
    assert_eq!(a.text(), before, "redo must not write what was refused");
}

#[test]
fn an_address_that_does_not_parse_opens_nothing_and_the_window_says_so() {
    let mut ws = Ws::new("unparsed");
    let a = ws.page("Script", "[bank](https://x:99999/../../../../etc/passwd) [app](zz://[/../../etc/passwd) [web](https://a.example)\n");
    let mut h = ws.window(&a);
    for words in ["bank", "app"] {
        h.get_by_role_and_label(Role::Link, words).click();
        assert!(asked(&mut h).0.is_empty(), "{words}");
        assert!(h.query_by_label("Open this address?").is_none(), "{words}");
        assert!(h.state().status().contains("cannot be opened"), "{}", h.state().status());
    }
    // The launch cannot be observed, so what was asked for is said.
    h.get_by_role_and_label(Role::Link, "web").click();
    asked(&mut h);
    assert!(h.state().status().contains("https://a.example/"), "{}", h.state().status());
}

#[test]
fn edit_link_left_unchanged_says_only_that_nothing_was_changed() {
    let mut ws = Ws::new("unchanged");
    let a = ws.page("Script", "[site](https://a.example) end\n");
    let mut h = ws.window(&a);
    at_end(&mut h, 0);
    press(&mut h, Modifiers::COMMAND, Key::Home);
    key(&mut h, Key::ArrowRight);
    key(&mut h, Key::ArrowRight);
    press(&mut h, Modifiers::ALT, Key::Enter);
    press_button(&mut h, "Edit link");
    key(&mut h, Key::Enter);
    assert_eq!(h.state().status(), "Nothing was changed.");
}

#[test]
fn marks_chosen_or_armed_are_dropped_with_the_page_an_undo_or_another_clients_edit() {
    let mut ws = Ws::new("pending");
    let a = ws.page("A", "<div>x</div>\n");
    let b = ws.page("B", "<div>x</div>\n");
    let c = ws.page("C", "text\n");
    let mut h = ws.window(&a);
    let empty_line = |h: &mut H| {
        let rect = blocks(h)[1].rect;
        h.hover_at(rect.center());
        h.drag_at(rect.center());
        h.drop_at(rect.center());
        h.run();
    };
    let show = |h: &mut H, page: &Made| {
        h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": page.id })).unwrap();
        h.run();
    };
    let choose = |h: &mut H| {
        press(h, Modifiers::COMMAND, Key::B);
        h.get_by_label("Next typed text: bold");
    };
    // Another page.
    empty_line(&mut h);
    choose(&mut h);
    show(&mut h, &b);
    empty_line(&mut h);
    assert!(h.query_by_label_contains("Next typed text").is_none());
    type_text(&mut h, "new");
    assert_eq!(b.body(), "<div>x</div>\n\nnew\n");
    // Another client's edit, and an undo.
    show(&mut h, &a);
    empty_line(&mut h);
    for drop in ["edit", "undo"] {
        choose(&mut h);
        if drop == "edit" {
            h.state_mut().run_as("page.create", &json!({ "title": "O" }), &Actor::mcp(None)).unwrap();
        } else {
            h.state_mut().run_command("edit.undo", &json!({})).unwrap();
        }
        h.run();
        assert!(h.query_by_label_contains("Next typed text").is_none(), "{drop}");
    }
    // Armed at a caret, then the page left and come back to.
    show(&mut h, &c);
    at_end(&mut h, 0);
    choose(&mut h);
    show(&mut h, &a);
    show(&mut h, &c);
    assert!(h.query_by_label_contains("Next typed text").is_none());
    at_end(&mut h, 0);
    type_text(&mut h, "Z");
    assert_eq!(c.body(), "textZ\n");
}

#[test]
fn a_link_that_two_files_claim_is_marked_and_says_so_and_can_be_pointed_elsewhere() {
    let mut ws = Ws::new("ambiguous");
    let b = ws.page("Harbour", "about\n");
    let c = ws.page("Quay", "stone\n");
    let a = ws.page("Script", &format!("see [it]({})\n", b.dest.replacen("harbour", "old-name", 1)));
    std::fs::copy(&b.file, b.file.with_file_name(b.dest.replacen("harbour", "copy", 1))).unwrap();
    let mut h = ws.window(&a);
    assert!(described(&h, "it").contains("Several files claim this page"), "{}", described(&h, "it"));
    click_link(&mut h, "it");
    assert_eq!(title(&h), "Script", "it opens nothing");
    assert!(h.query_by_label_contains("Several files claim this page").is_some());
    h.get_by_role_and_label(Role::Button, "Link to another page…").click();
    h.run();
    type_text(&mut h, "qua");
    key(&mut h, Key::Enter);
    assert_eq!(a.body(), format!("see [it]({})\n", c.dest));
}
