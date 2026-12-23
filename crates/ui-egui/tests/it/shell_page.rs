//! US-L1-24 and US-L1-03: the editor area shows the text of a page, or says why it cannot.
use egui::vec2;
use egui_kittest::kittest::Queryable;
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE};
use serde_json::json;

use crate::shell::{Scratch, harness_sized, open, registry, workspace};

/// The only page file of the workspace made by `workspace`.
fn page_file(project: &std::path::Path) -> std::path::PathBuf {
    let dir = project.join("notecraft").join("pages");
    std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "md")).unwrap()
}

/// Test-only registries cannot leave `page.get` out of the builtin commands, so the case "the
/// text cannot be read" is the real one: a page file that is not UTF-8 text shows why, not a body.
#[test]
fn a_page_whose_text_cannot_be_read_shows_why_instead_of_a_body() {
    let s = Scratch::new("body-missing");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let file = page_file(&project);
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.extend_from_slice(&[0xFF, 0xFE, b'\n']);
    std::fs::write(&file, bytes).unwrap();
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    let h = harness_sized(app, vec2(1000.0, 640.0));
    h.get_by_label_contains("not UTF-8");
}

#[test]
fn without_page_get_the_window_says_the_text_cannot_be_shown_yet() {
    let s = Scratch::new("body-missing-cmd");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry().without("page.get"));
    open(&mut app, &project);
    app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    let h = harness_sized(app, vec2(1000.0, 640.0));
    h.get_by_label_contains("cannot be shown yet");
}

#[test]
fn with_page_get_the_open_page_shows_the_body_of_its_file_and_is_editable() {
    let s = Scratch::new("body-shown");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let file = page_file(&project);
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("\nBody line from the file\n");
    std::fs::write(&file, text).unwrap();
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    let opened = app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    assert_eq!(opened["readOnly"], false);
    let h = harness_sized(app, vec2(1000.0, 640.0));
    h.get_by_label_contains("Body line from the file");
}
