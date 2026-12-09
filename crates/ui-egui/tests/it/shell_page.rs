//! US-L1-24: the editor area shows the text of a page read-only, or says why it cannot.
use egui::vec2;
use egui_kittest::kittest::Queryable;
use notecraft_engine::{CmdResult, CommandSpec, Ctx, Field, Handler, Kind, ParamsSchema, Session};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE};
use serde_json::{Map, Value, json};

use crate::shell::{Scratch, harness_sized, open, registry, workspace};

fn page_get(_: &mut Ctx<'_>, _: &Map<String, Value>) -> CmdResult {
    Ok(json!({ "markdown": "Body line from the engine" }))
}

fn available(_: &Session) -> Option<&'static str> {
    None
}

static PAGE_FIELD: [Field; 1] = [Field { name: "page", kind: Kind::Id, required: true, description: "the page" }];

#[test]
fn without_page_get_the_window_says_the_text_cannot_be_shown_yet() {
    let s = Scratch::new("body-missing");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let mut app = NotecraftApp::new(registry());
    open(&mut app, &project);
    app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    let h = harness_sized(app, vec2(1000.0, 640.0));
    h.get_by_label_contains("cannot be shown yet");
}

#[test]
fn with_page_get_the_open_page_shows_its_text() {
    let s = Scratch::new("body-shown");
    let (project, ids) = workspace(&s, &["Alpha"]);
    let mut r = registry();
    r.register(CommandSpec {
        id: "page.get",
        label: "Read page",
        location: "Page",
        shortcut: None,
        params: ParamsSchema(&PAGE_FIELD),
        mutates: false,
        enabled: available,
        run: Handler::Apply(page_get),
    })
    .unwrap();
    let mut app = NotecraftApp::new(r);
    open(&mut app, &project);
    app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
    let h = harness_sized(app, vec2(1000.0, 640.0));
    h.get_by_label_contains("Body line from the engine");
}
