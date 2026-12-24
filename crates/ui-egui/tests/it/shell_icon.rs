//! US-L1-16 in the window: the icon in the tree and before the title (AT-L1-16-a), and the two
//! commands from the palette.
use egui::accesskit::Role;
use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE};
use serde_json::json;

use crate::shell::{CMD_SHIFT, Scratch, item, open, press, registry, titles, workspace};

const NO_FONT: &str = "the app's font does not have this emoji";

fn app_with(s: &Scratch) -> (NotecraftApp, Vec<String>) {
    let (project, ids) = workspace(s, &["Alpha", "Beta"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    (app, ids)
}

/// A harness that draws a missing glyph as a box, as the app does (egui_kittest panics on one by
/// default).
fn harness_sized(app: NotecraftApp, size: egui::Vec2) -> Harness<'static, NotecraftApp> {
    let mut h = Harness::builder().with_size(size).build_ui_state(
        |ui, app: &mut NotecraftApp| {
            ui.ctx().set_missing_glyph_policy(egui::epaint::text::MissingGlyphPolicy::Tofu);
            app.ui(ui);
        },
        app,
    );
    h.run();
    h
}

/// Runs a command from the palette, on the page under the tree's cursor.
fn palette(h: &mut Harness<'static, NotecraftApp>, command: &str) {
    press(h, CMD_SHIFT, Key::P);
    h.get_by_role_and_label(Role::TextInput, "Search commands").type_text(command);
    h.run();
    press(h, Modifiers::NONE, Key::Enter);
}

// AT-L1-16-a
#[test]
fn at_l1_16_a_the_tree_shows_the_icon_before_the_title_and_null_removes_it() {
    let s = Scratch::new("icon-tree");
    let (mut app, ids) = app_with(&s);
    app.run_command("page.setIcon", &json!({ "page": ids[0], "icon": "🎬" })).unwrap();
    app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    assert_eq!(titles(&h), ["🎬 Alpha", "Beta"]);
    h.get_by_role_and_label(Role::Document, "🎬 Alpha");
    h.state_mut().run_command("page.setIcon", &json!({ "page": ids[0], "icon": null })).unwrap();
    h.run();
    assert_eq!(titles(&h), ["Alpha", "Beta"]);
}

/// Every string painted in the last frame.
fn painted(h: &Harness<'static, NotecraftApp>) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.output().shapes.iter().for_each(|c| walk(&c.shape, &mut out));
    out
}

// Review R1. `shell::harness_sized` keeps egui_kittest's policy, which panics on any glyph the
// fonts would draw as a box.
#[test]
fn an_icon_the_fonts_cannot_draw_is_no_box_and_the_window_says_so() {
    let s = Scratch::new("icon-nofont");
    let (mut app, ids) = app_with(&s);
    app.run_command("page.setIcon", &json!({ "page": ids[0], "icon": "🥑" })).unwrap();
    app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    let mut h = crate::shell::harness_sized(app, vec2(1000.0, 640.0));
    assert!(painted(&h).iter().any(|t| t == "Alpha"), "{:?}", painted(&h));
    assert!(!painted(&h).iter().any(|t| t.contains('🥑')), "{:?}", painted(&h));
    for role in [Role::TreeItem, Role::Document] {
        let node = h.get_by_role_and_label(role, "🥑 Alpha");
        assert_eq!(node.accesskit_node().description().as_deref(), Some(NO_FONT), "{role:?}");
    }
    assert!(item(&h, Role::TreeItem, "Beta").accesskit_node().description().is_none());
    item(&h, Role::TreeItem, "Alpha").hover();
    for _ in 0..120 {
        h.step();
    }
    assert!(painted(&h).iter().any(|t| t == NO_FONT), "{:?}", painted(&h));
}

#[test]
fn an_icon_the_fonts_can_draw_is_painted_before_the_title() {
    let s = Scratch::new("icon-drawn");
    let (app, ids) = app_with(&s);
    let mut h = crate::shell::harness_sized(app, vec2(1000.0, 640.0));
    // A picture, a symbol with the emoji selector, and a sign the text font has.
    for icon in ["🎬", "❤\u{FE0F}", "©\u{FE0F}"] {
        h.state_mut().run_command("page.setIcon", &json!({ "page": ids[0], "icon": icon })).unwrap();
        h.run();
        assert!(painted(&h).iter().any(|t| *t == format!("{icon} Alpha")), "{icon}: {:?}", painted(&h));
        assert!(item(&h, Role::TreeItem, "Alpha").accesskit_node().description().is_none(), "{icon}");
    }
}

#[test]
fn the_palette_asks_for_the_icon_and_an_empty_answer_removes_it() {
    let s = Scratch::new("icon-palette");
    let (app, _) = app_with(&s);
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    palette(&mut h, "Set page icon");
    let prompt = h.get_by_role(Role::TextInput);
    assert!(prompt.accesskit_node().label().unwrap().contains("icon"));
    prompt.type_text("🎬");
    h.run();
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(titles(&h)[0], "🎬 Alpha");
    palette(&mut h, "Set page icon");
    press(&mut h, Modifiers::NONE, Key::Enter);
    assert_eq!(titles(&h)[0], "Alpha");
}

#[test]
fn duplicate_page_runs_from_the_palette_on_the_selected_page() {
    let s = Scratch::new("dup-palette");
    let (app, _) = app_with(&s);
    let mut h = harness_sized(app, vec2(1000.0, 640.0));
    palette(&mut h, "Duplicate page");
    assert_eq!(titles(&h), ["Alpha", "Alpha (copy)", "Beta"]);
    item(&h, Role::TreeItem, "Alpha (copy)");
}
