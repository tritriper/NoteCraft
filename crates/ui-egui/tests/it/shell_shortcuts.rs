//! Shell shortcuts per spec gate-2.5: palette modes, `Mod+K` left to the editor, the F6 ring.
use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_engine::{Actor, Session};
use notecraft_ui_egui::NotecraftApp;
use serde_json::json;

use crate::shell::{CMD_SHIFT, Scratch, harness, item, open, press, registry, workspace};

const COMMANDS_INPUT: &str = "Search commands";
const PAGES_INPUT: &str = "Search pages";

fn is_open(h: &egui_kittest::Harness<'static, NotecraftApp>, label: &str) -> bool {
    h.query_by_role_and_label(Role::Dialog, label).is_some()
}

#[test]
fn mod_shift_p_opens_commands_mode_and_mod_p_opens_pages_mode() {
    let s = Scratch::new("sc-modes");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, CMD_SHIFT, Key::P);
    assert!(is_open(&h, "Command palette"));
    assert!(h.get_by_role_and_label(Role::TextInput, COMMANDS_INPUT).is_focused());
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert!(!is_open(&h, "Command palette"));
    press(&mut h, Modifiers::COMMAND, Key::P);
    assert!(is_open(&h, "Open page"), "pages mode is named in the dialog");
    assert!(h.get_by_role_and_label(Role::TextInput, PAGES_INPUT).is_focused());
    assert!(!is_open(&h, "Command palette"));
}

#[test]
fn mod_k_in_the_shell_opens_no_palette() {
    let s = Scratch::new("sc-modk");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, Modifiers::COMMAND, Key::K);
    assert!(!is_open(&h, "Command palette") && !is_open(&h, "Open page"));
    press(&mut h, Modifiers::NONE, Key::F6);
    press(&mut h, Modifiers::NONE, Key::Enter);
    press(&mut h, Modifiers::COMMAND, Key::K);
    assert!(!is_open(&h, "Command palette") && !is_open(&h, "Open page"), "not from the page either");
}

#[test]
fn a_greater_than_first_in_pages_mode_switches_to_commands_without_keeping_it() {
    let s = Scratch::new("sc-gt");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, Modifiers::COMMAND, Key::P);
    h.get_by_role_and_label(Role::TextInput, PAGES_INPUT).type_text(">");
    h.run();
    h.run();
    assert!(is_open(&h, "Command palette"), "switched to commands mode");
    let input = h.get_by_role_and_label(Role::TextInput, COMMANDS_INPUT);
    assert!(input.accesskit_node().value().unwrap_or_default().is_empty(), "the > is not in the filter");
    assert!(input.is_focused());
    item(&h, Role::ListBoxOption, "Open trash");
    // Emptying the filter does not switch back.
    h.get_by_role_and_label(Role::TextInput, COMMANDS_INPUT).type_text("x");
    h.run();
    press(&mut h, Modifiers::NONE, Key::Backspace);
    assert!(is_open(&h, "Command palette"));
}

#[test]
fn mod_shift_p_inside_pages_mode_switches_to_commands() {
    let s = Scratch::new("sc-switch");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, Modifiers::COMMAND, Key::P);
    press(&mut h, CMD_SHIFT, Key::P);
    assert!(is_open(&h, "Command palette"));
}

#[test]
fn a_subsequence_of_a_nested_title_opens_that_page_from_pages_mode() {
    let s = Scratch::new("sc-nested");
    let (project, ids) = workspace(&s, &["Alpha", "Beta"]);
    {
        let mut session = Session::new(registry());
        let actor = Actor::cli(None);
        session.run("workspace.open", &json!({ "path": project.to_str().unwrap() }), &actor).unwrap();
        session.run("page.create", &json!({ "title": "Quarterly Roadmap", "parent": ids[0] }), &actor).unwrap();
        session.run("workspace.close", &json!({}), &actor).unwrap();
    }
    let mut h = harness(&project);
    press(&mut h, Modifiers::COMMAND, Key::P);
    item(&h, Role::ListBoxOption, "Quarterly Roadmap");
    h.get_by_role_and_label(Role::TextInput, PAGES_INPUT).type_text("qrdm");
    h.run();
    assert!(h.query_all_by_role(Role::ListBoxOption).all(|n| n.accesskit_node().label().is_none_or(|l| !l.contains("Beta"))), "filtered");
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert!(!is_open(&h, "Open page"), "closed after opening");
    assert_eq!(h.state().open_page_title().as_deref(), Some("Quarterly Roadmap"));
}

#[test]
fn ui_palette_over_the_channel_takes_a_mode_and_refuses_an_unknown_one() {
    use notecraft_ui_egui::ControlHost;
    let s = Scratch::new("sc-chan");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut host = ControlHost::new(NotecraftApp::new(registry()), Session::new(registry()));
    host.handle("workspace.open", &json!({ "path": project.to_str().unwrap() })).unwrap();
    host.handle("ui.palette", &json!({ "mode": "commands" })).unwrap();
    let labels = |host: &mut ControlHost| -> Vec<String> {
        let t = host.handle("ui.inspect", &json!({})).unwrap();
        t["nodes"].as_array().unwrap().iter().filter_map(|n| n["label"].as_str().map(str::to_owned)).collect()
    };
    assert!(labels(&mut host).iter().any(|l| l == "Command palette"));
    assert!(host.handle("ui.palette", &json!({ "mode": "bogus" })).is_err());
    let mut host = ControlHost::new(NotecraftApp::new(registry()), Session::new(registry()));
    host.handle("workspace.open", &json!({ "path": project.to_str().unwrap() })).unwrap();
    host.handle("ui.palette", &json!({})).unwrap();
    assert!(labels(&mut host).iter().any(|l| l == "Open page"), "pages is the default");
}

#[test]
fn f6_walks_tree_page_status_line_and_back() {
    let s = Scratch::new("sc-ring");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    let mut h = crate::shell::harness_sized(app, egui::vec2(1000.0, 640.0));
    press(&mut h, Modifiers::NONE, Key::F6);
    assert!(item(&h, Role::TreeItem, "Alpha").is_focused(), "tree");
    press(&mut h, Modifiers::NONE, Key::Enter);
    press(&mut h, Modifiers::NONE, Key::F6);
    assert!(item(&h, Role::Document, "Alpha").is_focused(), "page");
    press(&mut h, Modifiers::NONE, Key::F6);
    assert!(h.get_by_role_and_label(Role::Status, "Status").is_focused(), "status line");
    press(&mut h, Modifiers::NONE, Key::F6);
    assert!(item(&h, Role::TreeItem, "Alpha").is_focused(), "wraps to the tree");
    press(&mut h, Modifiers::SHIFT, Key::F6);
    assert!(h.get_by_role_and_label(Role::Status, "Status").is_focused(), "backwards to the status line");
    press(&mut h, Modifiers::SHIFT, Key::F6);
    assert!(item(&h, Role::Document, "Alpha").is_focused(), "page");
}
