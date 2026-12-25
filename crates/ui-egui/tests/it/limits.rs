//! US-L1-21, window half: a page over the size limit opens read-only and says so, and what
//! NoteCraft says about the undo history is shown.
use egui::accesskit::Role;
use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE, UI_SOURCE_MODE};
use serde_json::json;

use crate::shell::{Scratch, harness_sized, item, open, registry, workspace};

const SAID: &str = "over 10 MiB: only its first part is shown";

fn says(h: &Harness<'static, NotecraftApp>, needle: &str) -> bool {
    h.query_all_by(|_| true).any(|n| {
        let n = n.accesskit_node();
        n.label().or_else(|| n.value()).is_some_and(|l| l.contains(needle))
    })
}

#[test]
fn a_page_over_the_limit_opens_read_only_and_says_that_a_part_is_shown() {
    let s = Scratch::new("huge");
    let (project, ids) = workspace(&s, &["Huge"]);
    let file = std::fs::read_dir(project.join("notecraft/pages")).unwrap().flatten().next().unwrap().path();
    let mut text = std::fs::read_to_string(&file).unwrap();
    // One line past the limit: what is shown ends before it, so the window has little to draw.
    text.push_str("\nfirst words\n\n");
    text.push_str(&"x".repeat(11 << 20));
    std::fs::write(&file, &text).unwrap();
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    let opened = app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    assert_eq!(opened["readOnly"], json!(true));
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    assert!(says(&h, SAID));
    let block = item(&h, Role::Paragraph, "first words");
    assert!(block.accesskit_node().is_read_only());

    h.state_mut().run_command(UI_SOURCE_MODE, &json!({ "on": true })).unwrap();
    h.run();
    assert!(says(&h, SAID));
    assert!(item(&h, Role::MultilineTextInput, "Markdown source").accesskit_node().is_read_only());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn dropping_the_oldest_undo_steps_is_said_in_the_status_line() {
    let s = Scratch::new("trim");
    let (project, ids) = workspace(&s, &["Steps"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    let icons = ["\u{1F4C4}", "\u{1F4DD}"];
    for n in 0..=1000 {
        app.run_command("page.setIcon", &json!({ "page": ids[0], "icon": icons[n % 2] })).unwrap();
    }
    assert!(app.status().contains("Undo history is full"), "{}", app.status());
}

#[test]
fn a_file_that_appears_with_a_name_that_is_not_opened_is_said_in_the_status_line() {
    let s = Scratch::new("skipped");
    let (project, _) = workspace(&s, &["A"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    std::fs::write(project.join("notecraft/pages/CON.md"), "x\n").unwrap();
    app.run_command("workspace.rescan", &json!({})).unwrap();
    assert!(app.status().contains("CON.md"), "{}", app.status());
}
