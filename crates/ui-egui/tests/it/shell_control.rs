//! US-L1-24 through the control channel's dispatch (`ControlHost::handle`, no socket needed).
use notecraft_engine::Session;
use notecraft_ui_egui::{ControlHost, NotecraftApp};
use serde_json::{Value, json};

use crate::shell::{Scratch, registry, workspace};

fn host() -> ControlHost {
    ControlHost::new(NotecraftApp::new(registry()), Session::new(registry()))
}

fn labels(inspect: &Value) -> Vec<String> {
    inspect["nodes"].as_array().unwrap().iter().filter_map(|n| n["label"].as_str().or(n["value"].as_str()).map(str::to_owned)).collect()
}

#[test]
fn workspace_open_from_the_channel_updates_the_window() {
    let s = Scratch::new("ctl-open");
    let (project, _) = workspace(&s, &["Alpha", "Beta"]);
    let mut h = host();
    let before = labels(&h.handle("ui.inspect", &json!({})).unwrap());
    assert!(before.iter().any(|l| l.contains("Open or create")), "empty state first");
    h.handle("workspace.open", &json!({ "path": project.to_str().unwrap() })).unwrap();
    let after = labels(&h.handle("ui.inspect", &json!({})).unwrap());
    assert!(after.iter().any(|l| l.contains("Alpha")) && after.iter().any(|l| l.contains("Beta")), "{after:?}");
    assert!(!after.iter().any(|l| l.contains("Open or create")));
}

#[test]
fn a_mutating_command_from_the_channel_shows_in_the_window_tree() {
    let s = Scratch::new("ctl-mut");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = host();
    h.handle("workspace.open", &json!({ "path": project.to_str().unwrap() })).unwrap();
    h.handle("page.create", &json!({ "title": "Gamma" })).unwrap();
    let after = labels(&h.handle("ui.inspect", &json!({})).unwrap());
    assert!(after.iter().any(|l| l.contains("Gamma")), "{after:?}");
}

#[test]
fn ui_palette_through_the_channel_shows_the_focused_palette_in_the_tree() {
    let s = Scratch::new("ctl-pal");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = host();
    h.handle("workspace.open", &json!({ "path": project.to_str().unwrap() })).unwrap();
    h.handle("ui.palette", &json!({ "mode": "commands" })).unwrap();
    let tree = h.handle("ui.inspect", &json!({})).unwrap();
    let focused = tree["nodes"].as_array().unwrap().iter().find(|n| n["focused"] == json!(true)).expect("a focused node");
    assert_eq!(focused["label"], json!("Search commands"));
}

#[test]
fn ui_screenshot_without_a_path_returns_the_png_inline_and_bounded() {
    let mut h = host();
    let r = h.handle("ui.screenshot", &json!({ "width": 320, "height": 200 })).unwrap();
    let b64 = r["base64"].as_str().expect("base64");
    assert!(b64.starts_with("iVBORw0KGgo"), "a PNG signature");
    assert_eq!(r["mime"], json!("image/png"));
    assert!(h.handle("ui.screenshot", &json!({ "width": 8192, "height": 8192 })).is_err(), "bounded");
}

#[test]
fn the_shell_commands_are_listed_and_the_palette_has_its_shortcut() {
    let mut h = host();
    let list = h.handle("engine.commands", &json!({})).unwrap();
    let find = |id: &str| list["commands"].as_array().unwrap().iter().find(|c| c["id"] == json!(id)).cloned().unwrap_or_else(|| panic!("{id}"));
    for id in ["ui.openPage", "ui.sidebar", "ui.palette", "ui.trash"] {
        find(id);
    }
    assert_eq!(find("ui.palette")["shortcut"], json!("Mod+Shift+P"));
}
