//! US-L1-24: the application shell, off-screen (egui_kittest): layout, tree, keyboard, palette, trash.
use std::path::{Path, PathBuf};

use egui::accesskit::Role;
use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_engine::{Actor, Registry, Session};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE, UI_PALETTE, UI_SIDEBAR, UI_TRASH, register_commands};
use serde_json::{Value, json};

/// The command palette key (SPEC §5.1; `Mod+K` belongs to the editor's link field).
pub const CMD_SHIFT: Modifiers = Modifiers { command: true, shift: true, ..Modifiers::NONE };

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("nc-us2124-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn registry() -> Registry {
    let mut r = Registry::builtin();
    register_commands(&mut r).unwrap();
    r
}

/// A workspace made the way the CLI makes one: another session, closed again afterwards.
/// Returns the project folder and the page ids in creation order.
pub fn workspace(s: &Scratch, titles: &[&str]) -> (PathBuf, Vec<String>) {
    let project = s.0.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let mut session = Session::new(Registry::builtin());
    let actor = Actor::cli(None);
    session.run("workspace.create", &json!({ "path": project.to_str().unwrap(), "name": "Demo" }), &actor).unwrap();
    let ids =
        titles.iter().map(|t| session.run("page.create", &json!({ "title": t }), &actor).unwrap()["page"].as_str().unwrap().to_string()).collect();
    session.run("workspace.close", &json!({}), &actor).unwrap();
    (project, ids)
}

pub fn open(app: &mut NotecraftApp, project: &Path) {
    app.run_command("workspace.open", &json!({ "path": project.to_str().unwrap() })).unwrap();
}

pub fn harness_sized(app: NotecraftApp, size: egui::Vec2) -> Harness<'static, NotecraftApp> {
    let mut h = Harness::builder().with_size(size).build_ui_state(|ui, app: &mut NotecraftApp| app.ui(ui), app);
    h.run();
    h
}

pub fn harness(project: &Path) -> Harness<'static, NotecraftApp> {
    let mut app = NotecraftApp::new(registry());
    open(&mut app, project);
    harness_sized(app, vec2(1000.0, 640.0))
}

pub fn press(h: &mut Harness<'static, NotecraftApp>, mods: Modifiers, key: Key) {
    h.key_press_modifiers(mods, key);
    h.run();
}

pub fn titles(h: &Harness<'static, NotecraftApp>) -> Vec<String> {
    h.query_all_by_role(Role::TreeItem).filter_map(|n| n.accesskit_node().label()).collect()
}

pub fn find<'a>(h: &'a Harness<'static, NotecraftApp>, role: Role, contains: &str) -> Option<egui_kittest::Node<'a>> {
    h.query_all_by_role(role).find(|n| n.accesskit_node().label().is_some_and(|l| l.contains(contains)))
}

pub fn item<'a>(h: &'a Harness<'static, NotecraftApp>, role: Role, contains: &str) -> egui_kittest::Node<'a> {
    find(h, role, contains).unwrap_or_else(|| panic!("no {role:?} containing {contains:?}"))
}

pub fn disjoint(a: egui::Rect, b: egui::Rect) -> bool {
    !a.intersects(b)
}

// ---- AT-L1-24-b ----

#[test]
fn at_l1_24_b_a_wide_window_shows_the_sidebar_beside_the_editor_and_nothing_overlaps() {
    let s = Scratch::new("wide");
    let (project, _) = workspace(&s, &["Alpha"]);
    let h = harness(&project);
    let l = h.state().layout();
    let (side, editor) = (l.sidebar.expect("sidebar"), l.editor.expect("editor"));
    assert!(disjoint(side, editor) && disjoint(side, l.status) && disjoint(editor, l.status), "{l:?}");
    h.get_by_role_and_label(Role::Tree, "Pages");
}

#[test]
fn at_l1_24_b_a_narrow_window_collapses_the_sidebar_to_a_toggle_and_nothing_overlaps() {
    let s = Scratch::new("narrow");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    assert!(h.state().layout().sidebar.is_some());
    // Resizing the same window.
    h.set_size(vec2(360.0, 640.0));
    h.run();
    let l = h.state().layout();
    assert!(l.sidebar.is_none(), "collapsed: {l:?}");
    let editor = l.editor.expect("editor");
    assert!(disjoint(editor, l.status), "{l:?}");
    assert!(h.query_by_role_and_label(Role::Tree, "Pages").is_none());
    // The toggle shows the pages in place of the editor, never over it.
    h.get_by_role_and_label(Role::Button, "Show pages").click();
    h.run();
    let l = h.state().layout();
    let side = l.sidebar.expect("sidebar after the toggle");
    assert!(l.editor.is_none_or(|e| disjoint(side, e)), "{l:?}");
    assert!(disjoint(side, l.status), "{l:?}");
}

#[test]
fn at_l1_24_b_every_region_lies_inside_the_window_at_both_sizes() {
    let s = Scratch::new("inside");
    let (project, _) = workspace(&s, &["Alpha"]);
    for size in [vec2(360.0, 500.0), vec2(1000.0, 640.0)] {
        let mut app = NotecraftApp::new(registry());
        open(&mut app, &project);
        let h = harness_sized(app, size);
        let l = h.state().layout();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size).expand(1.0);
        for r in [l.sidebar, l.editor, Some(l.status)].into_iter().flatten() {
            assert!(window.contains_rect(r), "{r:?} in {size:?}");
        }
    }
}

// ---- the tree and its keyboard (AT-L1-02-d, UI half) ----

#[test]
fn the_tree_lists_the_pages_of_the_workspace() {
    let s = Scratch::new("list");
    let (project, _) = workspace(&s, &["Alpha", "Beta"]);
    let h = harness(&project);
    let t = titles(&h);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(t.iter().any(|x| x.starts_with("Alpha")) && t.iter().any(|x| x.starts_with("Beta")));
}

#[test]
fn at_l1_02_d_arrows_move_focus_right_and_left_expand_and_collapse_enter_opens() {
    let s = Scratch::new("keys");
    let (project, ids) = workspace(&s, &["Alpha", "Beta"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command("page.create", &json!({ "title": "Child", "parent": ids[0] })).unwrap();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    press(&mut h, Modifiers::NONE, Key::F6);
    assert!(item(&h, Role::TreeItem, "Alpha").is_focused(), "F6 focuses the tree");
    press(&mut h, Modifiers::NONE, Key::ArrowDown);
    assert!(item(&h, Role::TreeItem, "Beta").is_focused());
    press(&mut h, Modifiers::NONE, Key::ArrowUp);
    // Right expands, again goes to the child; Left goes back to the parent, then collapses.
    assert_eq!(titles(&h).len(), 2);
    press(&mut h, Modifiers::NONE, Key::ArrowRight);
    assert_eq!(titles(&h).len(), 3, "expanded");
    press(&mut h, Modifiers::NONE, Key::ArrowRight);
    assert!(item(&h, Role::TreeItem, "Child").is_focused());
    press(&mut h, Modifiers::NONE, Key::ArrowLeft);
    assert!(item(&h, Role::TreeItem, "Alpha").is_focused());
    press(&mut h, Modifiers::NONE, Key::ArrowLeft);
    assert_eq!(titles(&h).len(), 2, "collapsed");
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(h.state().open_page_title().as_deref(), Some("Alpha"));
}

#[test]
fn at_l1_02_d_alt_shift_arrows_reorder_through_page_move() {
    let s = Scratch::new("reorder");
    let (project, _) = workspace(&s, &["Alpha", "Beta", "Gamma"]);
    let mut h = harness(&project);
    press(&mut h, Modifiers::NONE, Key::F6);
    press(&mut h, Modifiers::ALT | Modifiers::SHIFT, Key::ArrowDown);
    let t = titles(&h);
    assert!(t[0].starts_with("Beta") && t[1].starts_with("Alpha"), "{t:?}");
    assert!(item(&h, Role::TreeItem, "Alpha").is_focused(), "focus follows the moved page");
    press(&mut h, Modifiers::ALT | Modifiers::SHIFT, Key::ArrowUp);
    assert!(titles(&h)[0].starts_with("Alpha"));
    // It was a real, undoable command.
    assert!(h.state_mut().run_command("edit.undo", &json!({})).is_ok());
}

#[test]
fn at_l1_02_a_dropping_a_page_onto_another_makes_it_the_last_child() {
    let s = Scratch::new("drop");
    let (project, ids) = workspace(&s, &["Alpha", "Beta"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    // The target already has a child: the dropped page lands after it.
    let kid = app.run_command("page.create", &json!({ "title": "Kid", "parent": ids[0] })).unwrap()["page"].as_str().unwrap().to_string();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    let target = item(&h, Role::TreeItem, "Alpha").rect();
    let from = item(&h, Role::TreeItem, "Beta").rect();
    h.drag_at(from.center());
    h.run();
    h.hover_at(target.center());
    h.run();
    h.drop_at(target.center());
    h.run();
    let list = h.state_mut().run_command("page.list", &json!({ "parent": ids[0] })).unwrap();
    assert_eq!(list["items"][0]["id"], json!(kid), "{list}");
    assert_eq!(list["items"][1]["id"], json!(ids[1]), "{list}");
}

#[test]
fn dragging_a_page_onto_its_own_descendant_is_refused_by_the_window_and_nothing_moves() {
    let s = Scratch::new("drop-cycle");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command("page.create", &json!({ "title": "Kid", "parent": ids[0] })).unwrap();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    press(&mut h, Modifiers::NONE, Key::F6);
    press(&mut h, Modifiers::NONE, Key::ArrowRight);
    let from = item(&h, Role::TreeItem, "Alpha").rect();
    let onto = item(&h, Role::TreeItem, "Kid").rect();
    let before = h.state().status().to_owned();
    h.drag_at(from.center());
    h.run();
    h.hover_at(onto.center());
    h.run();
    h.drop_at(onto.center());
    h.run();
    // The window never asked the engine: an engine refusal would have been said in the status line.
    assert_eq!(h.state().status(), before, "the drop was refused before any command ran");
    let roots = h.state_mut().run_command("page.list", &json!({})).unwrap();
    assert_eq!(roots["items"][0]["id"], json!(ids[0]), "{roots}");
    let kids = h.state_mut().run_command("page.list", &json!({ "parent": ids[0] })).unwrap();
    assert_eq!(kids["items"].as_array().unwrap().len(), 1, "{kids}");
}

#[test]
fn a_drop_over_rows_scrolled_out_of_view_moves_nothing() {
    let s = Scratch::new("drop-clip");
    let titles: Vec<String> = (0..30).map(|i| format!("Page {i:02}")).collect();
    let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
    let (project, ids) = workspace(&s, &refs);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    let mut h = harness_sized(app, vec2(1000.0, 300.0));
    let from = item(&h, Role::TreeItem, "Page 00").rect();
    // The status line lies where the hidden rows' rectangles would continue.
    let status = egui::pos2(from.center().x, h.state().layout().status.center().y);
    h.drag_at(from.center());
    h.run();
    h.hover_at(status);
    h.run();
    h.drop_at(status);
    h.run();
    let roots = h.state_mut().run_command("page.list", &json!({})).unwrap();
    assert_eq!(roots["items"].as_array().unwrap().len(), ids.len(), "nothing was moved below another page: {roots}");
}

// ---- AT-L1-24-a ----

#[test]
fn at_l1_24_a_from_the_keyboard_alone_focus_moves_tree_page_palette_and_back() {
    let s = Scratch::new("ring");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, Modifiers::NONE, Key::F6);
    assert!(item(&h, Role::TreeItem, "Alpha").is_focused(), "tree");
    press(&mut h, Modifiers::NONE, Key::Enter);
    press(&mut h, Modifiers::NONE, Key::F6);
    assert!(item(&h, Role::Document, "Alpha").is_focused(), "page");
    press(&mut h, CMD_SHIFT, Key::P);
    assert!(h.get_by_role_and_label(Role::TextInput, "Search commands").is_focused(), "palette");
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert!(h.query_by_role_and_label(Role::TextInput, "Search commands").is_none(), "palette closed");
    assert!(item(&h, Role::Document, "Alpha").is_focused(), "back on the page");
    press(&mut h, Modifiers::SHIFT, Key::F6);
    assert!(item(&h, Role::TreeItem, "Alpha").is_focused(), "back on the tree");
}

#[test]
fn at_l1_24_a_tab_moves_from_the_tree_to_the_page() {
    let s = Scratch::new("tab");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, Modifiers::NONE, Key::F6);
    press(&mut h, Modifiers::NONE, Key::Enter);
    press(&mut h, Modifiers::NONE, Key::Tab);
    assert!(item(&h, Role::Document, "Alpha").is_focused());
}

// ---- the palette ----

#[test]
fn the_palette_lists_commands_filters_by_typing_and_disables_what_it_cannot_ask_for() {
    let s = Scratch::new("palette");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, CMD_SHIFT, Key::P);
    item(&h, Role::ListBoxOption, "Open trash");
    let all = h.query_all_by_role(Role::ListBoxOption).count();
    h.get_by_role_and_label(Role::TextInput, "Search commands").type_text("trash");
    h.run();
    assert!(h.query_all_by_role(Role::ListBoxOption).count() < all, "typing filters");
    item(&h, Role::ListBoxOption, "Open trash");
    // A command whose parameters the palette cannot ask for is listed, disabled, with a reason.
    let mut h2 = harness(&project);
    press(&mut h2, CMD_SHIFT, Key::P);
    let mv = item(&h2, Role::ListBoxOption, "Move page");
    assert!(mv.accesskit_node().is_disabled());
    assert!(mv.accesskit_node().label().unwrap().contains("needs"), "{:?}", mv.accesskit_node().label());
}

#[test]
fn enter_in_the_palette_runs_the_first_command_and_shows_its_effect() {
    let s = Scratch::new("run");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut h = harness(&project);
    press(&mut h, CMD_SHIFT, Key::P);
    h.get_by_role_and_label(Role::TextInput, "Search commands").type_text("New page");
    h.run();
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(titles(&h).len(), 2, "page.create ran through the palette");
    assert!(h.query_by_role_and_label(Role::TextInput, "Search commands").is_none(), "the palette closes after a run");
}

// ---- trash ----

#[test]
fn the_trash_view_restores_deletes_and_says_automatic_purge_is_not_applied() {
    let s = Scratch::new("trash");
    let (project, ids) = workspace(&s, &["Alpha", "Beta"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command("page.trash", &json!({ "page": ids[0] })).unwrap();
    app.run_command("page.trash", &json!({ "page": ids[1] })).unwrap();
    app.run_command(UI_TRASH, &json!({})).unwrap();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    h.get_by_label_contains("not applied");
    item(&h, Role::ListItem, "Alpha");
    item(&h, Role::Button, "Restore Alpha").click();
    h.run();
    assert!(find(&h, Role::ListItem, "Alpha").is_none());
    assert!(titles(&h).iter().any(|t| t.starts_with("Alpha")), "back in the tree");
    item(&h, Role::Button, "Delete forever Beta").click();
    h.run();
    item(&h, Role::Button, "Confirm delete forever Beta").click();
    h.run();
    assert!(find(&h, Role::ListItem, "Beta").is_none());
    let gone = h.state_mut().run_command("page.list", &json!({ "includeTrashed": true })).unwrap();
    assert_eq!(gone["items"].as_array().unwrap().len(), 1, "{gone}");
}

#[test]
fn empty_trash_removes_every_trashed_page() {
    let s = Scratch::new("empty");
    let (project, ids) = workspace(&s, &["Alpha", "Beta"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    for id in &ids {
        app.run_command("page.trash", &json!({ "page": id })).unwrap();
    }
    app.run_command(UI_TRASH, &json!({})).unwrap();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    h.get_by_role_and_label(Role::Button, "Empty trash").click();
    h.run();
    h.get_by_role_and_label(Role::Button, "Confirm empty trash").click();
    h.run();
    let all = h.state_mut().run_command("page.list", &json!({ "includeTrashed": true })).unwrap();
    assert!(all["items"].as_array().unwrap().is_empty(), "{all}");
}

// ---- the page ----

#[test]
fn an_open_page_is_not_marked_read_only_and_offers_a_line_to_type_on() {
    let s = Scratch::new("page");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    let h = harness_sized(app, vec2(1000.0, 640.0));
    let doc = item(&h, Role::Document, "Alpha");
    // A document node is read-only by default for assistive technology; the line inside says it can be typed on.
    assert!(!doc.accesskit_node().data().is_read_only(), "no read-only flag");
    let line = h.get_by_role_and_label(Role::Paragraph, "Empty page. Write here, or type / to add a heading, a list, an image…");
    assert_eq!(line.accesskit_node().description().as_deref(), Some("Editable text"));
}

#[test]
fn the_status_line_names_the_workspace_and_counts_pages() {
    let s = Scratch::new("status");
    let (project, _) = workspace(&s, &["Alpha", "Beta"]);
    let h = harness(&project);
    h.get_by_label_contains("Demo");
    h.get_by_label_contains("2 pages");
    h.get_by_label_contains("Saved");
}

#[test]
fn a_command_error_is_announced_in_a_polite_live_region() {
    let s = Scratch::new("live");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    // A cycle: moving a page under itself.
    let e = app.run_command("page.move", &json!({ "page": ids[0], "parent": ids[0] })).unwrap_err();
    assert_eq!(e.to_json()["code"], json!("would_create_cycle"));
    let h = harness_sized(app, vec2(1000.0, 640.0));
    let said = h.get_by_label_contains("can't be moved inside itself");
    assert_eq!(said.accesskit_node().live(), egui::accesskit::Live::Polite);
}

// ---- commands of the shell ----

#[test]
fn ui_sidebar_hides_and_shows_the_sidebar_and_ui_palette_opens_the_palette() {
    let s = Scratch::new("cmds");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command(UI_SIDEBAR, &json!({ "show": false })).unwrap();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    assert!(h.state().layout().sidebar.is_none());
    h.state_mut().run_command(UI_SIDEBAR, &json!({ "show": true })).unwrap();
    h.run();
    assert!(h.state().layout().sidebar.is_some());
    h.state_mut().run_command(UI_PALETTE, &json!({ "mode": "commands" })).unwrap();
    h.run();
    assert!(h.get_by_role_and_label(Role::TextInput, "Search commands").is_focused());
    let bad = h.state_mut().run_command(UI_SIDEBAR, &json!({ "show": "yes" })).unwrap_err();
    assert_eq!(bad.to_json()["code"], json!("invalid_params"));
    let missing = h.state_mut().run_command(UI_OPEN_PAGE, &json!({ "page": "00000000000000000000000000" })).unwrap_err();
    assert_eq!(missing.to_json()["code"], json!("not_found"));
}

#[test]
fn a_second_session_s_pages_show_after_the_window_opens_the_workspace_again() {
    // AT-L1-01-f, window half: pages created by another process appear on reopen.
    let s = Scratch::new("reopen");
    let (project, _) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command("workspace.close", &json!({})).unwrap();
    let mut other = Session::new(Registry::builtin());
    other.run("workspace.open", &json!({ "path": project.to_str().unwrap() }), &Actor::mcp(None)).unwrap();
    let r: Value = other.run("page.create", &json!({ "title": "FromMcp" }), &Actor::mcp(None)).unwrap();
    assert!(r["page"].is_string());
    other.run("workspace.close", &json!({}), &Actor::mcp(None)).unwrap();
    open(&mut app, &project);
    let h = harness_sized(app, vec2(1000.0, 640.0));
    let t = titles(&h);
    assert!(t.iter().any(|x| x.starts_with("Alpha")) && t.iter().any(|x| x.starts_with("FromMcp")), "{t:?}");
}
