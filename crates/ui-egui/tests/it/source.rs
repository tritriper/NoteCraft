//! US-L1-22, window half: source mode for a page, off-screen (egui_kittest). The file is read back.
use std::path::PathBuf;

use egui::accesskit::Role;
use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE, UI_SOURCE_MODE};
use serde_json::json;

use crate::shell::{Scratch, find, harness_sized, item, open, press, registry, workspace};

const EXTRA: &str = "\nfirst line\n\nsecond line\n\n<!-- kept -->\n";
/// Ctrl as a keyboard sends it off macOS: `egui` goes to the start of the text with `ctrl`.
const TOP: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };

struct W {
    _s: Scratch,
    project: PathBuf,
    ids: Vec<String>,
    file: PathBuf,
    h: Harness<'static, NotecraftApp>,
}

impl W {
    /// A window on page "Alpha" (and a page "Beta") with a few lines of body; `eol` ends its lines.
    fn new(tag: &str, eol: &str) -> W {
        let s = Scratch::new(tag);
        let (project, ids) = workspace(&s, &["Alpha", "Beta"]);
        let file = std::fs::read_dir(project.join("notecraft").join("pages"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("alpha"))
            .unwrap();
        let text = std::fs::read_to_string(&file).unwrap() + EXTRA;
        std::fs::write(&file, text.replace('\n', eol)).unwrap();
        let mut app = NotecraftApp::new(registry());
        open(&mut app, &project);
        app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
        let h = harness_sized(app, vec2(1000.0, 640.0));
        W { _s: s, project, ids, file, h }
    }

    fn file(&self) -> String {
        std::fs::read_to_string(&self.file).unwrap()
    }

    fn enter(&mut self) {
        let r = self.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": true })).unwrap();
        assert_eq!(r, json!({ "page": self.ids[0], "on": true }));
        self.h.run();
    }

    fn editor(&self) -> egui_kittest::Node<'_> {
        item(&self.h, Role::MultilineTextInput, "Markdown source")
    }

    fn text(&self) -> String {
        self.editor().accesskit_node().value().unwrap_or_default()
    }

    /// Types `typed` at the end of the line that holds `needle`, from the keyboard.
    fn type_after(&mut self, needle: &str, typed: &str) {
        let line = self.text().lines().position(|l| l.contains(needle)).unwrap();
        press(&mut self.h, TOP, Key::Home);
        for _ in 0..line {
            press(&mut self.h, Modifiers::NONE, Key::ArrowDown);
        }
        press(&mut self.h, Modifiers::NONE, Key::End);
        self.editor().type_text(typed);
        self.h.run();
    }

    fn save(&mut self) {
        press(&mut self.h, Modifiers::COMMAND, Key::S);
    }

    fn source_shown(&self) -> bool {
        find(&self.h, Role::MultilineTextInput, "Markdown source").is_some()
    }
}

#[test]
fn at_l1_22_a_editing_one_block_in_source_mode_and_switching_back_keeps_the_other_bytes() {
    for (tag, eol) in [("a-lf", "\n"), ("a-crlf", "\r\n")] {
        let mut w = W::new(tag, eol);
        let before = w.file();
        w.enter();
        assert!(w.text().starts_with("---\n"), "the whole file, front matter included: {:?}", w.text());
        w.type_after("first line", " edited");
        assert_eq!(w.file(), before, "nothing is written while typing");
        item(&w.h, Role::Button, "Show blocks").click();
        w.h.run();
        assert!(!w.source_shown());
        assert_eq!(w.file(), before.replace("first line", "first line edited"), "{eol:?}");
        w.h.get_by_label_contains("first line edited");
    }
}

#[test]
fn switching_without_a_change_writes_nothing_and_the_command_toggles() {
    let mut w = W::new("toggle", "\r\n");
    let before = w.file();
    let at = std::fs::metadata(&w.file).unwrap().modified().unwrap();
    let on = w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({})).unwrap();
    assert_eq!(on["on"], json!(true));
    w.h.run();
    let off = w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({})).unwrap();
    assert_eq!(off["on"], json!(false));
    w.h.run();
    assert!(!w.source_shown());
    assert_eq!((w.file(), std::fs::metadata(&w.file).unwrap().modified().unwrap()), (before, at));
}

#[test]
fn the_editor_has_a_role_and_a_name_takes_focus_and_is_left_with_escape_or_f6() {
    let mut w = W::new("a11y", "\n");
    item(&w.h, Role::Button, "Source").click();
    w.h.run();
    assert!(w.editor().is_focused(), "focus moved into the editor");
    press(&mut w.h, Modifiers::NONE, Key::Escape);
    assert!(!w.editor().is_focused(), "no trap");
    assert!(item(&w.h, Role::Button, "Show blocks").is_focused(), "Escape lands on the way back");
    press(&mut w.h, Modifiers::NONE, Key::Enter);
    assert!(!w.source_shown());
    w.enter();
    press(&mut w.h, Modifiers::NONE, Key::F6);
    assert!(!w.editor().is_focused(), "F6 leaves");
    press(&mut w.h, Modifiers::SHIFT, Key::F6);
    assert!(w.editor().is_focused(), "and comes back");
}

#[test]
fn at_l1_22_b_saving_over_a_change_on_disk_keeps_my_text_and_writes_nothing() {
    let mut w = W::new("stale", "\n");
    w.enter();
    w.type_after("first line", " mine");
    let outside = w.file().replace("second line", "theirs");
    std::fs::write(&w.file, &outside).unwrap();
    w.save();
    assert_eq!(w.file(), outside);
    assert!(w.text().contains("first line mine"), "{:?}", w.text());
    assert!(w.h.state().status().contains("changed on disk"), "{}", w.h.state().status());
    let e = w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": false })).unwrap_err();
    assert_eq!(e.to_json()["code"], json!("conflict"));
    w.h.run();
    assert!(w.source_shown(), "switching back cannot drop the text");
    // Nor can opening another page or closing the workspace.
    let e = w.h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": w.ids[1] })).unwrap_err();
    assert_eq!(e.to_json()["code"], json!("conflict"));
    let e = w.h.state_mut().run_command("workspace.close", &json!({})).unwrap_err();
    assert_eq!(e.to_json()["details"]["reason"], json!("unsavedSource"));
    w.h.run();
    assert!(w.text().contains("first line mine"));
    // Discarding is the explicit way out.
    item(&w.h, Role::Button, "Discard").click();
    w.h.run();
    assert!(!w.source_shown());
    assert_eq!(w.file(), outside);
    w.h.get_by_label_contains("theirs");
}

#[test]
fn at_l1_22_b_a_front_matter_that_no_longer_parses_says_its_line_and_writes_nothing() {
    let mut w = W::new("broken", "\n");
    let before = w.file();
    w.enter();
    let line = before.lines().position(|l| l.starts_with("title:")).unwrap() + 2;
    press(&mut w.h, TOP, Key::Home);
    for _ in 0..line - 2 {
        press(&mut w.h, Modifiers::NONE, Key::ArrowDown);
    }
    press(&mut w.h, Modifiers::NONE, Key::End);
    press(&mut w.h, Modifiers::NONE, Key::Enter);
    w.editor().type_text("not yaml");
    w.h.run();
    w.save();
    assert_eq!(w.file(), before);
    assert!(w.h.state().status().contains(&format!("line {line}")), "{}", w.h.state().status());
    assert!(w.text().contains("not yaml"));
}

#[test]
fn a_save_keeps_source_mode_open_and_a_later_save_uses_the_new_revision() {
    let mut w = W::new("twice", "\n");
    w.enter();
    w.type_after("first line", " one");
    w.save();
    assert!(w.file().contains("first line one"), "{}", w.h.state().status());
    w.type_after("second line", " two");
    w.save();
    assert!(w.file().contains("second line two"), "{}", w.h.state().status());
    assert!(w.source_shown());
}

#[test]
fn an_unchanged_editor_follows_a_change_made_by_a_command() {
    let mut w = W::new("follow", "\n");
    w.enter();
    w.h.state_mut().run_command("page.rename", &json!({ "page": w.ids[0], "title": "Renamed" })).unwrap();
    w.h.run();
    assert!(w.text().contains("title: Renamed"), "{:?}", w.text());
}

#[test]
fn source_mode_needs_a_page_and_takes_one_by_id() {
    let mut w = W::new("param", "\n");
    w.h.state_mut().run_command("workspace.close", &json!({})).unwrap();
    let project = w.project.clone();
    open(w.h.state_mut(), &project);
    let e = w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": true })).unwrap_err();
    assert_eq!(e.to_json()["code"], json!("disabled"));
    let r = w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "page": w.ids[1], "on": true })).unwrap();
    assert_eq!(r, json!({ "page": w.ids[1], "on": true }));
    w.h.run();
    assert!(w.text().contains("title: Beta"));
}

#[test]
fn a_repaired_front_matter_keeps_the_page_shown_under_its_own_id() {
    let mut w = W::new("repair", "\n");
    w.h.state_mut().run_command("workspace.close", &json!({})).unwrap();
    let good = w.file();
    std::fs::write(&w.file, good.replace("order: V\n", "order: V\nstray\n")).unwrap();
    let project = w.project.clone();
    open(w.h.state_mut(), &project);
    let list = w.h.state_mut().run_command("page.list", &json!({})).unwrap();
    let broken = list["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).find(|id| w.ids.iter().all(|k| k != id)).unwrap();
    w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "page": broken, "on": true })).unwrap();
    w.h.run();
    let line = w.text().lines().position(|l| l == "stray").unwrap();
    press(&mut w.h, TOP, Key::Home);
    for _ in 0..line {
        press(&mut w.h, Modifiers::NONE, Key::ArrowDown);
    }
    press(&mut w.h, Modifiers::NONE, Key::End);
    for _ in 0.."stray".len() + 1 {
        press(&mut w.h, Modifiers::NONE, Key::Backspace);
    }
    w.save();
    assert_eq!(w.file(), good, "{}", w.h.state().status());
    let off = w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": false })).unwrap();
    assert_eq!(off["page"], json!(w.ids[0]));
    w.h.run();
    assert_eq!(w.h.state().open_page_title().as_deref(), Some("Alpha"));
    w.h.get_by_label_contains("first line");
}

#[test]
fn undo_in_the_editor_does_not_bring_back_the_text_of_another_page() {
    let mut w = W::new("undo-page", "\n");
    w.enter();
    w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "page": w.ids[1], "on": true })).unwrap();
    w.h.run();
    let beta = w.text();
    assert!(beta.contains("title: Beta"), "{beta:?}");
    press(&mut w.h, Modifiers::COMMAND, Key::Z);
    assert_eq!(w.text(), beta);
}

#[test]
fn undo_in_the_editor_does_not_bring_back_a_text_older_than_the_file() {
    let mut w = W::new("undo-stale", "\n");
    w.enter();
    w.type_after("first line", " mine");
    let outside = w.file().replace("second line", "theirs");
    std::fs::write(&w.file, &outside).unwrap();
    w.save();
    w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "discard": true })).unwrap();
    w.h.run();
    w.enter();
    press(&mut w.h, Modifiers::COMMAND, Key::Z);
    assert_eq!(w.text(), outside);
    w.save();
    assert_eq!(w.file(), outside);
    // Nor the text from before a command that changed the file under the open editor.
    w.h.state_mut().run_command("page.rename", &json!({ "page": w.ids[0], "title": "Renamed" })).unwrap();
    w.h.run();
    press(&mut w.h, Modifiers::COMMAND, Key::Z);
    assert!(w.text().contains("title: Renamed"), "{:?}", w.text());
}

#[test]
fn the_status_line_does_not_say_saved_while_the_text_is_not() {
    let mut w = W::new("status", "\n");
    w.enter();
    w.h.get_by_label("Saved");
    w.type_after("first line", " mine");
    w.h.get_by_label("Not saved");
    assert!(w.h.query_by_label("Saved").is_none());
    w.save();
    w.h.get_by_label("Saved");
    assert!(w.h.query_by_label("Not saved").is_none());
}

#[test]
fn the_blocks_follow_an_undo_made_after_leaving_source_mode() {
    let mut w = W::new("undo-blocks", "\n");
    w.enter();
    w.type_after("first line", " edited");
    w.save();
    w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": false })).unwrap();
    w.h.run();
    w.h.get_by_label_contains("first line edited");
    w.h.state_mut().run_command("edit.undo", &json!({})).unwrap();
    w.h.run();
    assert!(w.h.query_by_label_contains("first line edited").is_none());
    w.h.get_by_label_contains("first line");
}

#[test]
fn discarding_for_a_page_that_is_not_in_source_mode_is_refused() {
    let mut w = W::new("discard-other", "\n");
    w.enter();
    w.type_after("first line", " mine");
    let e = w.h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "page": w.ids[1], "discard": true })).unwrap_err();
    assert_eq!(e.to_json()["code"], json!("invalid_params"));
    w.h.run();
    assert!(w.text().contains("first line mine"), "{:?}", w.text());
}

#[test]
fn a_file_with_a_byte_order_mark_keeps_it_through_source_mode() {
    let mut w = W::new("bom", "\r\n");
    w.h.state_mut().run_command("workspace.close", &json!({})).unwrap();
    let before = format!("\u{FEFF}{}", w.file());
    std::fs::write(&w.file, &before).unwrap();
    let project = w.project.clone();
    open(w.h.state_mut(), &project);
    w.h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": w.ids[0] })).unwrap();
    w.enter();
    assert!(w.text().starts_with("---\n"), "{:?}", w.text());
    w.type_after("first line", " edited");
    w.save();
    assert_eq!(w.file(), before.replace("first line", "first line edited"), "{}", w.h.state().status());
}

#[test]
fn a_conflicted_page_is_shown_in_source_mode_and_saving_it_with_its_markers_says_so() {
    let mut w = W::new("conflicted", "\n");
    let marked = format!("{}<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n", w.file());
    std::fs::write(&w.file, &marked).unwrap();
    w.enter();
    assert_eq!(w.text(), marked);
    w.type_after("first line", " mine");
    w.save();
    assert_eq!(w.file(), marked.replace("first line", "first line mine"));
    assert!(w.h.state().status().contains("still holds a conflict"), "{}", w.h.state().status());
    assert!(w.text().contains("first line mine"));
}

#[test]
fn at_l1_25_c_alt_gr_in_source_mode_types_and_neither_deletes_undoes_nor_saves() {
    let mut w = W::new("altgr", "\n");
    let before = w.file();
    w.enter();
    w.type_after("first line", " more");
    let typed = w.text();
    let alt_gr = Modifiers { ctrl: true, command: true, alt: true, ..Modifiers::NONE };
    // Ctrl+W, +U, +K and +H delete in a text field, Ctrl+Z undoes, Ctrl+S saves.
    for (key, text) in [(Key::W, Some("{")), (Key::H, Some("[")), (Key::U, None), (Key::K, None), (Key::Z, None), (Key::S, None)] {
        let events = &mut w.h.input_mut().events;
        events.push(egui::Event::ModifiersChanged(alt_gr));
        events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: alt_gr });
        events.extend(text.map(|t| egui::Event::Text(t.to_owned())));
        events.push(egui::Event::ModifiersChanged(Modifiers::NONE));
        w.h.run();
    }
    assert_eq!(w.text(), typed.replace("first line more", "first line more{["));
    assert_eq!(w.file(), before, "nothing was saved");
}
