//! US-L1-13, window half, off-screen (egui_kittest): the rescan when the window gets focus back,
//! the conflicted page and the conflicts panel. The files are read back.

use std::path::PathBuf;

use egui::accesskit::Role;
use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_engine::Actor;
use notecraft_ui_egui::{NotecraftApp, UI_CONFLICTS, UI_OPEN_PAGE, UI_SOURCE_MODE};
use serde_json::json;

use crate::shell::{Scratch, find, harness_sized, item, open, press, registry, workspace};

struct W {
    _s: Scratch,
    project: PathBuf,
    ids: Vec<String>,
    file: PathBuf,
    h: Harness<'static, NotecraftApp>,
}

impl W {
    /// A window on page "Alpha" (and a page "Beta"), Alpha holding two paragraphs; `change`
    /// rewrites Alpha's file before the window opens it.
    fn new(tag: &str, change: impl Fn(&str) -> String) -> W {
        let s = Scratch::new(tag);
        let (project, ids) = workspace(&s, &["Alpha", "Beta"]);
        let file = std::fs::read_dir(project.join("notecraft").join("pages"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("alpha"))
            .unwrap();
        let text = std::fs::read_to_string(&file).unwrap() + "\nfirst line\n\nsecond line\n";
        std::fs::write(&file, change(&text)).unwrap();
        let mut app = NotecraftApp::new(registry());
        open(&mut app, &project);
        app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
        let h = harness_sized(app, vec2(1000.0, 640.0));
        W { _s: s, project, ids, file, h }
    }

    fn file(&self) -> String {
        std::fs::read_to_string(&self.file).unwrap()
    }

    /// The window loses focus, `outside` runs, and the window gets focus back.
    fn away(&mut self, outside: impl FnOnce(&W)) {
        self.h.input_mut().focused = false;
        self.h.run();
        outside(self);
        self.h.input_mut().focused = true;
        self.h.run();
    }

    fn labels(&self) -> Vec<String> {
        self.h
            .query_all_by(|_| true)
            .filter_map(|n| {
                let n = n.accesskit_node();
                n.label().or_else(|| n.value())
            })
            .collect()
    }

    fn says(&self, needle: &str) -> bool {
        self.labels().iter().any(|l| l.contains(needle))
    }
}

fn marked(text: &str) -> String {
    text.replace("second line\n", "<<<<<<< HEAD\nsecond line, ours\n=======\nsecond line, theirs\n>>>>>>> origin/main\n")
}

#[test]
fn at_l1_13_a_focus_coming_back_refreshes_the_open_page_keeps_the_caret_and_says_undo_was_cleared() {
    let mut w = W::new("us13-a", str::to_string);
    item(&w.h, Role::Paragraph, "second line").click();
    w.h.run();
    press(&mut w.h, Modifiers::NONE, Key::End);
    item(&w.h, Role::Paragraph, "second line").type_text(" typed");
    w.h.run();
    assert!(w.file().contains("second line typed"), "{}", w.file());
    w.away(|w| std::fs::write(&w.file, w.file().replace("first line", "added outside\n\nfirst line")).unwrap());
    assert!(find(&w.h, Role::Paragraph, "added outside").is_some(), "{:?}", w.labels());
    assert!(w.h.state().status().contains("Undo history for Alpha was cleared"), "{}", w.h.state().status());
    // The caret stayed in its paragraph, though it moved down.
    let block = item(&w.h, Role::Paragraph, "second line typed");
    assert!(block.is_focused());
    block.type_text("!");
    w.h.run();
    assert!(w.file().contains("second line typed!"), "{}", w.file());
}

#[test]
fn at_l1_13_a_an_unsaved_source_text_is_never_replaced() {
    let mut w = W::new("us13-a-source", str::to_string);
    w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": true })).unwrap();
    w.h.run();
    item(&w.h, Role::MultilineTextInput, "Markdown source").type_text("mine");
    w.h.run();
    let outside = w.file().replace("first line", "theirs");
    let beta = std::fs::read_dir(w.project.join("notecraft").join("pages"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("beta"))
        .unwrap();
    w.away(|w| {
        std::fs::write(&w.file, &outside).unwrap();
        let text = std::fs::read_to_string(&beta).unwrap().replace("title: Beta", "title: Gamma");
        std::fs::write(&beta, text).unwrap();
    });
    assert!(find(&w.h, Role::TreeItem, "Gamma").is_some(), "the rescan ran: {:?}", w.labels());
    let shown = item(&w.h, Role::MultilineTextInput, "Markdown source").accesskit_node().value().unwrap();
    assert!(shown.contains("mine") && !shown.contains("theirs"), "{shown}");
    press(&mut w.h, Modifiers::COMMAND, Key::S);
    assert_eq!(w.file(), outside, "saving over a newer file is refused");
}

#[test]
fn at_l1_13_c_a_conflicted_page_explains_itself_and_is_repaired_in_source_mode() {
    let mut w = W::new("us13-c", marked);
    let before = w.file();
    assert!(w.says("Git conflict"), "{:?}", w.labels());
    assert!(w.says("second line, theirs"), "the file is shown: {:?}", w.labels());
    assert!(find(&w.h, Role::Paragraph, "first line").is_none(), "no editable block");
    item(&w.h, Role::Button, "Fix in source mode").click();
    w.h.run();
    let editor = item(&w.h, Role::MultilineTextInput, "Markdown source");
    assert_eq!(editor.accesskit_node().value().unwrap(), before, "the whole file, front matter included");
    let replace = |w: &mut W, text: &str| {
        item(&w.h, Role::MultilineTextInput, "Markdown source").focus();
        w.h.run();
        press(&mut w.h, Modifiers::COMMAND, Key::A);
        item(&w.h, Role::MultilineTextInput, "Markdown source").type_text(text);
        w.h.run();
        press(&mut w.h, Modifiers::COMMAND, Key::S);
    };
    // Saved with its markers: written, and still conflicted.
    let still = before.replace("second line, ours", "kept");
    replace(&mut w, &still);
    assert_eq!(w.file(), still, "{}", w.h.state().status());
    assert!(w.h.state().status().contains("still"), "{}", w.h.state().status());
    let resolved = before.replace("<<<<<<< HEAD\n", "").replace("=======\nsecond line, theirs\n>>>>>>> origin/main\n", "");
    replace(&mut w, &resolved);
    assert_eq!(w.file(), resolved, "{}", w.h.state().status());
    w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": false })).unwrap();
    w.h.run();
    assert!(find(&w.h, Role::Paragraph, "second line, ours").is_some(), "{:?}", w.labels());
    assert!(!w.says("Git conflict"), "{:?}", w.labels());
}

#[test]
fn at_l1_13_d_a_duplicated_id_shows_both_files_read_only_and_writes_nothing() {
    let mut w = W::new("us13-d", str::to_string);
    let copy = w.project.join("notecraft").join("pages").join("copy-of-alpha.md");
    let text = w.file();
    let other = text.replace("first line", "the other copy");
    w.away(|_| std::fs::write(&copy, &other).unwrap());
    let name = w.file.file_name().unwrap().to_string_lossy().into_owned();
    for needle in ["copy-of-alpha.md", name.as_str(), "the other copy", "first line", "same id"] {
        assert!(w.says(needle), "{needle}: {:?}", w.labels());
    }
    assert!(find(&w.h, Role::Paragraph, "first line").is_none(), "no editable block");
    assert!(find(&w.h, Role::Button, "Fix in source mode").is_none());
    let rows = w.h.query_all_by_role(Role::TreeItem).filter(|n| n.accesskit_node().label().is_some_and(|l| l.contains("Alpha"))).count();
    assert_eq!(rows, 1, "one row for the one id");
    assert!(item(&w.h, Role::TreeItem, "Alpha").accesskit_node().label().unwrap().contains("conflict"));
    // The other pages can still be reached from the keyboard.
    item(&w.h, Role::TreeItem, "Alpha").focus();
    w.h.run();
    press(&mut w.h, Modifiers::NONE, Key::ArrowDown);
    assert!(item(&w.h, Role::TreeItem, "Beta").is_focused());
    assert_eq!((w.file(), std::fs::read_to_string(&copy).unwrap()), (text, other));
}

#[test]
fn at_l1_13_c_the_conflicts_panel_lists_them_and_opens_one_from_the_keyboard() {
    let mut w = W::new("us13-panel", marked);
    w.h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": w.ids[1] })).unwrap();
    let r = w.h.state_mut().run_command(UI_CONFLICTS, &json!({})).unwrap();
    assert_eq!(r, json!({ "show": true, "conflicts": 1 }));
    w.h.run();
    assert!(item(&w.h, Role::Heading, "Conflicts").is_focused(), "{:?}", w.labels());
    let name = w.file.file_name().unwrap().to_string_lossy().into_owned();
    assert!(w.says(&name), "{:?}", w.labels());
    for _ in 0..6 {
        if find(&w.h, Role::Button, "Fix in source mode: Alpha").is_some_and(|b| b.is_focused()) {
            break;
        }
        press(&mut w.h, Modifiers::NONE, Key::Tab);
    }
    press(&mut w.h, Modifiers::NONE, Key::Enter);
    assert!(find(&w.h, Role::MultilineTextInput, "Markdown source").is_some(), "{:?}", w.labels());
}

#[test]
fn f6_reaches_the_conflicts_panel_and_closing_it_returns_the_focus() {
    let mut w = W::new("us13-f6", marked);
    item(&w.h, Role::TreeItem, "Alpha").focus();
    w.h.run();
    let heading = |w: &W| item(&w.h, Role::Heading, "Conflicts").is_focused();
    w.h.state_mut().run_command(UI_CONFLICTS, &json!({})).unwrap();
    w.h.run();
    assert!(heading(&w));
    // Away and back again.
    press(&mut w.h, Modifiers::NONE, Key::F6);
    assert!(!heading(&w));
    press(&mut w.h, Modifiers::SHIFT, Key::F6);
    assert!(heading(&w), "{:?}", w.labels());
    item(&w.h, Role::Button, "Close conflicts").focus();
    w.h.run();
    press(&mut w.h, Modifiers::NONE, Key::Enter);
    assert!(item(&w.h, Role::TreeItem, "Alpha").is_focused(), "back where it was");
}

// Another actor reads the page first: the window shows the change all the same.
#[test]
fn a_read_by_another_actor_does_not_keep_the_change_from_the_window() {
    for (tag, away) in [("r1-back", true), ("r1-front", false)] {
        let mut w = W::new(tag, str::to_string);
        let outside = |w: &mut W| {
            let text = w.file().replace("first line", "added outside").replace("title: Alpha", "title: Renamed");
            std::fs::write(&w.file, text).unwrap();
            let page = w.ids[0].clone();
            w.h.state_mut().run_as("page.get", &json!({ "page": page }), &Actor::control()).unwrap();
        };
        if away {
            w.h.input_mut().focused = false;
            w.h.run();
            outside(&mut w);
            w.h.input_mut().focused = true;
        } else {
            outside(&mut w);
        }
        w.h.run();
        assert!(find(&w.h, Role::Paragraph, "added outside").is_some(), "{tag}: {:?}", w.labels());
        assert!(find(&w.h, Role::TreeItem, "Renamed").is_some(), "{tag}: {:?}", w.labels());
    }
}

// Opening a page that changed outside leaves the caret of the page before where it was.
#[test]
fn opening_a_page_changed_outside_does_not_put_the_caret_of_another_page_in_it() {
    let mut w = W::new("caret-page", str::to_string);
    let block = find(&w.h, Role::Paragraph, "first line").expect("the paragraph").rect().center();
    w.h.hover_at(block);
    w.h.drag_at(block);
    w.h.drop_at(block);
    w.h.run();
    let before = w.h.state().session().selection();
    assert!(before.is_some());
    let beta = w
        .file
        .parent()
        .unwrap()
        .read_dir()
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("beta"));
    let beta = beta.unwrap();
    std::fs::write(&beta, std::fs::read_to_string(&beta).unwrap() + "\nadded outside\n").unwrap();
    let id = w.ids[1].clone();
    w.h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": id })).unwrap();
    w.h.run();
    assert!(find(&w.h, Role::Paragraph, "added outside").is_some(), "{:?}", w.labels());
    assert_eq!(w.h.state().session().selection(), before);
}
