//! US-L1-10: the pages palette searches titles with folding.

use egui::Key;
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::shell::{Scratch, harness, press, workspace};
use notecraft_ui_egui::UI_PALETTE;

fn listed(h: &egui_kittest::Harness<'static, notecraft_ui_egui::NotecraftApp>, title: &str) -> usize {
    h.query_all_by_role(Role::Button).filter(|n| n.accesskit_node().label().as_deref() == Some(title)).count()
}

#[test]
fn the_pages_palette_finds_a_page_by_a_folded_title_and_opens_it() {
    let s = Scratch::new("folded");
    let (project, _) = workspace(&s, &["Budget", "Étang du parc", "Zebra"]);
    let mut h = harness(&project);
    h.state_mut().run_command(UI_PALETTE, &json!({ "mode": "pages" })).unwrap();
    h.run();
    let before = listed(&h, "Budget");
    h.get_by_role_and_label(Role::TextInput, "Search pages").type_text("etang");
    h.run();
    assert!(listed(&h, "Étang du parc") >= 1, "found without its accent");
    assert!(before >= 1 && listed(&h, "Budget") == 0, "the others are filtered out");
    press(&mut h, egui::Modifiers::NONE, Key::Enter);
    assert_eq!(h.state().open_page_title().as_deref(), Some("Étang du parc"));
}

#[test]
fn the_pages_palette_ranks_the_exact_title_first_and_still_matches_scattered_letters() {
    let s = Scratch::new("ranked");
    let (project, _) = workspace(&s, &["My garden", "Garden", "Quarterly Roadmap"]);
    for (typed, opened) in [("garden", "Garden"), ("qrdm", "Quarterly Roadmap")] {
        let mut h = harness(&project);
        h.state_mut().run_command(UI_PALETTE, &json!({ "mode": "pages" })).unwrap();
        h.run();
        h.get_by_role_and_label(Role::TextInput, "Search pages").type_text(typed);
        h.run();
        press(&mut h, egui::Modifiers::NONE, Key::Enter);
        assert_eq!(h.state().open_page_title().as_deref(), Some(opened), "{typed}");
    }
}
