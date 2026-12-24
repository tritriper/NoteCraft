//! US-L1-30, window half: the palette runs `page.renameFile` on the selected page.

use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use notecraft_ui_egui::NotecraftApp;
use serde_json::json;

use crate::shell::{CMD_SHIFT, Scratch, harness_sized, item, open, press, registry, workspace};

fn files(project: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(project.join("notecraft/pages"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".md"))
        .collect();
    names.sort();
    names
}

#[test]
fn the_palette_renames_the_file_of_the_selected_page_to_match_its_title() {
    let s = Scratch::new("renamefile");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command("page.rename", &json!({ "page": ids[0], "title": "Omega" })).unwrap();
    let mut h = harness_sized(app, egui::vec2(1000.0, 640.0));
    item(&h, Role::TreeItem, "Omega").click();
    h.run();
    assert!(files(&project)[0].starts_with("alpha-"));
    press(&mut h, CMD_SHIFT, Key::P);
    h.get_by_role_and_label(Role::TextInput, "Search commands").type_text("Rename file to match title");
    h.run();
    press(&mut h, Modifiers::NONE, Key::Enter);
    let names = files(&project);
    assert!(names.len() == 1 && names[0].starts_with("omega-"), "{names:?}");
}
