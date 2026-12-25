//! US-L1-28 in the window: the first launch, and what the empty places say.
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::{NotecraftApp, Pick};
use serde_json::json;

use crate::shell::{Scratch, harness_sized, press, registry};

type H = Harness<'static, NotecraftApp>;

fn launch() -> H {
    let mut app = NotecraftApp::new(registry());
    app.set_file_help(true, Box::new(|_| Ok(())));
    harness_sized(app, vec2(1000.0, 640.0))
}

/// Clicks `button`, and answers the dialog with `folder`.
fn choose(h: &mut H, button: &str, folder: &std::path::Path) -> Option<Pick> {
    h.get_by_role_and_label(Role::Button, button).click();
    h.run();
    let asked = h.state_mut().take_pick();
    h.state_mut().picked(Ok(vec![folder.to_path_buf()]));
    h.run();
    asked
}

#[test]
fn at_l1_28_a_a_first_launch_makes_a_workspace_and_opens_it_again() {
    let scratch = Scratch::new("wl-new");
    let mut h = launch();
    h.get_by_label_contains("plain Markdown files");
    // A closed dialog changes nothing.
    h.get_by_role_and_label(Role::Button, "Create…").click();
    h.run();
    h.state_mut().picked(Ok(Vec::new()));
    h.run();
    assert_eq!(choose(&mut h, "Create…", &scratch.0), Some(Pick::NewFolder));
    assert!(scratch.0.join("notecraft/workspace.json").is_file());
    h.get_by_label("No pages yet");
    h.get_by_role_and_label(Role::Button, "Create the first page").click();
    h.run();
    assert!(h.query_by_label("No pages yet").is_none());
    h.state_mut().run_command("workspace.close", &json!({})).unwrap();
    h.run();
    // Opened again, and made again where it is: the same one, on its first page.
    for (button, pick) in [("Open…", Pick::OpenFolder), ("Create…", Pick::NewFolder)] {
        assert_eq!(choose(&mut h, button, &scratch.0), Some(pick));
        assert!(h.state().open_page_title().is_some(), "{button}: {}", h.state().status());
        h.state_mut().run_command("workspace.close", &json!({})).unwrap();
        h.run();
    }
}

#[test]
fn at_l1_28_a_the_sample_goes_in_a_folder_of_its_own_and_is_found_again() {
    let scratch = Scratch::new("wl-sample");
    std::fs::write(scratch.0.join("mine.txt"), "x").unwrap();
    let mut h = launch();
    assert_eq!(choose(&mut h, "Try the sample workspace…", &scratch.0), Some(Pick::SampleFolder));
    assert_eq!(h.state().open_page_title().as_deref(), Some("Start here"), "{}", h.state().status());
    assert!(scratch.0.join("NoteCraft sample/notecraft").is_dir());
    assert!(!scratch.0.join("notecraft").exists());
    h.state_mut().run_command("page.create", &json!({ "title": "Mine" })).unwrap();
    h.state_mut().run_command("workspace.close", &json!({})).unwrap();
    h.run();
    choose(&mut h, "Try the sample workspace…", &scratch.0);
    h.get_by_label_contains("6 pages");
}

#[test]
fn a_folder_without_a_workspace_is_offered_one() {
    let scratch = Scratch::new("wl-offer");
    let mut h = launch();
    choose(&mut h, "Open…", &scratch.0);
    assert!(h.state().status().contains("There is no workspace yet"), "{}", h.state().status());
    assert!(!scratch.0.join("notecraft").exists());
    h.get_by_role_and_label(Role::Button, "Create a workspace there").click();
    h.run();
    assert!(scratch.0.join("notecraft/workspace.json").is_file());
}

#[test]
fn at_l1_28_b_an_empty_page_and_a_search_without_a_result_say_what_to_do() {
    let scratch = Scratch::new("wl-empty");
    let mut h = launch();
    choose(&mut h, "Create…", &scratch.0);
    h.state_mut().run_command("ui.palette", &json!({ "mode": "pages" })).unwrap();
    h.run();
    h.get_by_label_contains("There are no pages yet");
    press(&mut h, Modifiers::NONE, Key::Escape);
    let made = h.state_mut().run_command("page.create", &json!({ "title": "One" })).unwrap();
    h.state_mut().run_command("ui.openPage", &json!({ "page": made["page"] })).unwrap();
    h.run();
    let line = h.get_by_role(Role::Paragraph);
    assert!(line.accesskit_node().label().unwrap().contains("type / to add"), "the empty page says how to start");
    h.state_mut().run_command("ui.palette", &json!({ "mode": "pages" })).unwrap();
    h.run();
    h.event(Event::Text("zzzz".to_owned()));
    h.run();
    h.get_by_label_contains("No page has these words");
}
