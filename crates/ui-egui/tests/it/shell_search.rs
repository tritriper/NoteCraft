//! US-L1-10: the pages palette searches titles with folding.

use egui::Key;
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use crate::shell::{CMD_SHIFT, Scratch, find, harness, press, workspace};
use notecraft_engine::IndexStatus;
use notecraft_ui_egui::UI_PALETTE;

fn listed(h: &egui_kittest::Harness<'static, notecraft_ui_egui::NotecraftApp>, title: &str) -> usize {
    h.query_all_by_role(Role::ListBoxOption).filter(|n| n.accesskit_node().label().as_deref() == Some(title)).count()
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

#[test]
fn the_command_palette_does_not_run_a_search_whose_results_it_cannot_show() {
    let s = Scratch::new("searchcmd");
    let (project, _) = workspace(&s, &["Budget"]);
    let mut h = harness(&project);
    press(&mut h, CMD_SHIFT, Key::P);
    h.get_by_role_and_label(Role::TextInput, "Search commands").type_text("search.query");
    h.run();
    let entry = find(&h, Role::ListBoxOption, "Search").expect("the command is listed");
    assert!(entry.accesskit_node().is_disabled());
    assert!(entry.accesskit_node().label().is_some_and(|l| l.contains("Mod+P")));
}

#[test]
fn opening_a_workspace_indexes_its_text_without_a_query() {
    let s = Scratch::new("background");
    let (project, _) = workspace(&s, &["Budget"]);
    let mut h = harness(&project);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while h.state().session().index_status() != IndexStatus::Ready && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.run();
    }
    assert_eq!(h.state().session().index_status(), IndexStatus::Ready);
}

#[test]
fn while_the_text_is_indexed_frames_go_on_and_the_palette_finds_titles_and_says_so() {
    let s = Scratch::new("indexing");
    let (project, _) = workspace(&s, &["Budget", "Zebra"]);
    // A page big enough that indexing it takes far longer than the frames below.
    std::fs::write(project.join("notecraft/pages/big.md"), "slow words here\n\n".repeat(500_000)).unwrap();
    let mut h = harness(&project);
    h.state_mut().run_command(UI_PALETTE, &json!({ "mode": "pages" })).unwrap();
    h.run();
    h.get_by_role_and_label(Role::TextInput, "Search pages").type_text("budg");
    h.run();
    assert_eq!(h.state().session().index_status(), IndexStatus::Building, "the frames did not wait for the index");
    assert!(listed(&h, "Budget") >= 1 && listed(&h, "Zebra") == 0);
    assert!(h.query_by_label_contains("being indexed").is_some());
}
