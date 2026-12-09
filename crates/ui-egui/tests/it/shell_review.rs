//! US-L1-24 review fixes (PR #40): palette prompting and focus, a11y rects, trash focus and
//! confirmation, the palette dialog, the sidebar command, and what counts as covered.
use egui::accesskit::Role;
use egui::{Key, Modifiers, Rect, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE, UI_SIDEBAR, UI_TRASH};
use serde_json::json;

use crate::shell::{Scratch, find, harness, harness_sized, item, open, press, registry, titles, workspace};

// ---- R1: the palette asks for a value and keeps focus ----

#[test]
fn a_palette_command_that_needs_a_string_asks_for_it_with_focus_in_the_prompt_and_runs_with_the_typed_value() {
    let s = Scratch::new("ask");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, Modifiers::COMMAND, Key::K);
    h.get_by_role_and_label(Role::TextInput, "Search commands").type_text("Rename page");
    h.run();
    press(&mut h, Modifiers::NONE, Key::Enter);
    let prompt = h.get_by_role(Role::TextInput);
    assert!(prompt.accesskit_node().label().unwrap().contains("title"), "{:?}", prompt.accesskit_node().label());
    assert!(prompt.is_focused(), "the prompt input has egui focus");
    // Enter on an empty prompt does nothing, and focus stays.
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert!(h.get_by_role(Role::TextInput).is_focused());
    assert!(titles(&h)[0].starts_with("Alpha"), "nothing ran");
    h.get_by_role(Role::TextInput).type_text("Renamed");
    h.run();
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert!(titles(&h)[0].starts_with("Renamed"), "{:?}", titles(&h));
}

#[test]
fn enter_on_a_disabled_entry_or_an_empty_list_keeps_focus_in_the_palette_input() {
    let s = Scratch::new("enter-keeps");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, Modifiers::COMMAND, Key::K);
    for query in ["Move page", "zzzzzz"] {
        h.get_by_role_and_label(Role::TextInput, "Search commands").type_text(query);
        h.run();
        press(&mut h, Modifiers::NONE, Key::Enter);
        assert!(h.get_by_role_and_label(Role::TextInput, "Search commands").is_focused(), "{query}");
        press(&mut h, Modifiers::COMMAND, Key::A);
        press(&mut h, Modifiers::NONE, Key::Backspace);
    }
}

// ---- R3: the a11y nodes of the regions lie inside the window and apart ----

#[test]
fn the_tree_document_and_status_nodes_lie_inside_the_window_and_do_not_overlap() {
    let s = Scratch::new("a11y-rects");
    let (project, ids) = workspace(&s, &["Alpha"]);
    for size in [vec2(1000.0, 640.0), vec2(360.0, 500.0)] {
        let mut app = NotecraftApp::new(registry());
        open(&mut app, &project);
        app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
        let h = harness_sized(app, size);
        let window = Rect::from_min_size(egui::Pos2::ZERO, size).expand(1.0);
        let mut rects = vec![item(&h, Role::Document, "Alpha").rect(), item(&h, Role::Status, "Status").rect()];
        if size.x > 600.0 {
            rects.push(item(&h, Role::Tree, "Pages").rect());
        }
        for r in &rects {
            assert!(window.contains_rect(*r), "{r:?} in {size:?}");
        }
        for (i, a) in rects.iter().enumerate() {
            for b in rects.iter().skip(i + 1) {
                assert!(!a.intersects(*b), "{a:?} overlaps {b:?} at {size:?}");
            }
        }
    }
}

// ---- R7: trash ----

fn trashed(tag: &str, titles: &[&str]) -> (Scratch, NotecraftApp, Vec<String>) {
    let s = Scratch::new(&format!("trash-{tag}"));
    let (project, ids) = workspace(&s, titles);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    for id in &ids {
        app.run_command("page.trash", &json!({ "page": id })).unwrap();
    }
    app.run_command(UI_TRASH, &json!({})).unwrap();
    (s, app, ids)
}

#[test]
fn a_pending_empty_trash_confirmation_is_dropped_when_the_trash_changes() {
    let (_s, app, ids) = trashed("confirm", &["Alpha", "Beta"]);
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    h.get_by_role_and_label(Role::Button, "Empty trash").click();
    h.run();
    item(&h, Role::Button, "Confirm empty trash");
    // Something else restores a page: the question was about a different trash.
    h.state_mut().run_command("page.restore", &json!({ "page": ids[0] })).unwrap();
    h.run();
    assert!(find(&h, Role::Button, "Confirm empty trash").is_none());
    item(&h, Role::Button, "Empty trash");
}

#[test]
fn ui_trash_can_close_the_view_as_well_as_open_it() {
    let (_s, app, _) = trashed("close", &["Alpha"]);
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    item(&h, Role::Button, "Close trash");
    h.state_mut().run_command(UI_TRASH, &json!({ "show": false })).unwrap();
    h.run();
    assert!(find(&h, Role::Button, "Close trash").is_none(), "the trash view is closed");
    h.state_mut().run_command(UI_TRASH, &json!({ "show": true })).unwrap();
    h.run();
    item(&h, Role::Button, "Close trash");
}

#[test]
fn after_restore_focus_goes_to_the_next_trashed_row_and_then_to_the_trash_heading() {
    let (_s, app, _) = trashed("restore", &["Alpha", "Beta"]);
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    item(&h, Role::Button, "Restore Alpha").click();
    h.run();
    h.run();
    assert!(item(&h, Role::Button, "Restore Beta").is_focused(), "the next row");
    item(&h, Role::Button, "Restore Beta").click();
    h.run();
    h.run();
    assert!(item(&h, Role::Heading, "Trash").is_focused(), "no row is left: the heading");
}

#[test]
fn after_delete_forever_focus_goes_to_the_next_trashed_row() {
    let (_s, app, _) = trashed("delete", &["Alpha", "Beta"]);
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    item(&h, Role::Button, "Delete forever Alpha").click();
    h.run();
    item(&h, Role::Button, "Confirm delete forever Alpha").click();
    h.run();
    h.run();
    let focused = h.query_all_by_role(Role::Button).find(|n| n.is_focused()).and_then(|n| n.accesskit_node().label());
    assert!(focused.as_ref().is_some_and(|l| l.contains("Beta")), "{focused:?}");
}

// ---- R8: the palette is a dialog and its entries are named by their label first ----

#[test]
fn the_palette_overlay_is_a_dialog_and_an_entry_is_named_by_its_label_before_its_shortcut() {
    let s = Scratch::new("dialog");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    assert!(h.query_by_role_and_label(Role::Dialog, "Command palette").is_none());
    press(&mut h, Modifiers::COMMAND, Key::K);
    h.get_by_role_and_label(Role::Dialog, "Command palette");
    let entry = h
        .query_all_by_role(Role::Button)
        .filter_map(|n| n.accesskit_node().label())
        .find(|l| l.starts_with("Command palette"))
        .expect("an entry named by its label");
    assert!(entry.contains("Mod+K"), "the shortcut follows the label: {entry}");
}

// ---- R9: ui.sidebar follows what is shown ----

#[test]
fn ui_sidebar_toggles_what_is_shown_and_keeps_its_choice_across_a_resize() {
    let s = Scratch::new("sidebar");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    let mut h = harness_sized(app, vec2(360.0, 600.0));
    assert!(h.state().layout().sidebar.is_none());
    h.state_mut().run_command(UI_SIDEBAR, &json!({})).unwrap();
    h.run();
    assert!(h.state().layout().sidebar.is_some(), "a toggle on a narrow window shows the pages");
    h.set_size(vec2(1000.0, 600.0));
    h.run();
    assert!(h.state().layout().sidebar.is_some(), "still shown when wide");
    h.state_mut().run_command(UI_SIDEBAR, &json!({})).unwrap();
    h.run();
    assert!(h.state().layout().sidebar.is_none(), "a toggle hides what is shown");
}

// ---- R2: a command that cannot do all of its job is not counted as covered (rule 15) ----

#[test]
fn open_page_is_disabled_when_the_engine_cannot_read_the_page_text() {
    let app = NotecraftApp::new(registry().without("page.get"));
    assert!(!app.command_enabled(UI_OPEN_PAGE), "no page.get: the editor cannot show a body");
}

#[test]
fn open_page_is_enabled_with_page_get_but_the_editor_row_stays_uncovered_until_it_edits() {
    let app = NotecraftApp::new(registry());
    assert!(app.command_enabled(UI_OPEN_PAGE), "page.get exists: the editor can show a body");
    let features = notecraft_ui_egui::coverage();
    assert!(features.iter().any(|c| c.feature == "F-UI-02" && !c.covered), "F-UI-02 stays unchecked: the editor is read-only until phase B");
    assert!(features.iter().any(|c| c.feature == "F-DB-03" && !c.covered), "F-DB-03 needs the database commands");
}
