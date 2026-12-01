//! AT-L0-07-c: the open/create actions are reachable by keyboard and named in the accessibility tree.
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use notecraft_engine::Registry;
use notecraft_ui_egui::{NotecraftApp, UI_CREATE_WORKSPACE, UI_OPEN_WORKSPACE, register_commands};

fn harness() -> Harness<'static, NotecraftApp> {
    let mut registry = Registry::builtin();
    register_commands(&mut registry).unwrap();
    let mut h = Harness::new_ui_state(|ui, app: &mut NotecraftApp| app.ui(ui), NotecraftApp::new(registry));
    h.run();
    h
}

#[test]
fn at_l0_07_c_the_title_and_both_actions_are_in_the_tree_with_their_visible_labels() {
    let h = harness();
    h.get_by_label("Open or create a workspace");
    h.get_by_role_and_label(Role::Button, "Open…");
    h.get_by_role_and_label(Role::Button, "Create…");
}

#[test]
fn at_l0_07_c_tab_moves_focus_to_each_action_in_turn() {
    let mut h = harness();
    h.key_press(egui::Key::Tab);
    h.run();
    assert!(h.get_by_role_and_label(Role::Button, "Open…").is_focused());
    h.key_press(egui::Key::Tab);
    h.run();
    assert!(h.get_by_role_and_label(Role::Button, "Create…").is_focused());
    assert!(!h.get_by_role_and_label(Role::Button, "Open…").is_focused());
}

#[test]
fn at_l0_07_c_enter_on_a_focused_action_runs_its_command_and_says_it_is_not_available() {
    let mut h = harness();
    h.key_press(egui::Key::Tab);
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(h.state().last_command(), Some(UI_OPEN_WORKSPACE));
    let said = h.state().status().to_owned();
    assert!(said.contains("not available yet"), "{said}");
    h.get_by_label_contains("not available yet");
    h.get_by_role_and_label(Role::Button, "Create…").click();
    h.run();
    assert_eq!(h.state().last_command(), Some(UI_CREATE_WORKSPACE));
}
