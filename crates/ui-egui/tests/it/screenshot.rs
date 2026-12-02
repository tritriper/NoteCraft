//! AT-L0-07-a: the empty state is captured off-screen, with no window and no GPU.
use notecraft_engine::Registry;
use notecraft_ui_egui::{NotecraftApp, UI_SCREENSHOT, capture, register_commands};
use serde_json::json;

fn app() -> NotecraftApp {
    let mut registry = Registry::builtin();
    register_commands(&mut registry).unwrap();
    NotecraftApp::new(registry)
}

fn distinct_colours(px: &[u8]) -> usize {
    let mut seen: Vec<&[u8; 4]> = Vec::new();
    for p in px.as_chunks::<4>().0 {
        if !seen.contains(&p) {
            seen.push(p);
            if seen.len() > 8 {
                break;
            }
        }
    }
    seen.len()
}

#[test]
fn at_l0_07_a_the_empty_state_is_drawn_without_a_window() {
    let shot = capture::render(&mut app(), 640, 360, 1.0).unwrap();
    assert_eq!((shot.width, shot.height), (640, 360));
    assert_eq!(shot.rgba.len(), 640 * 360 * 4);
    assert!(distinct_colours(&shot.rgba) > 2, "text and buttons are drawn over the background");
}

#[test]
fn at_l0_07_a_colours_come_from_the_theme() {
    let mut light = app();
    light.set_dark(false);
    let mut dark = app();
    dark.set_dark(true);
    let l = capture::render(&mut light, 320, 200, 1.0).unwrap();
    let d = capture::render(&mut dark, 320, 200, 1.0).unwrap();
    assert_ne!(l.rgba.get(..4), d.rgba.get(..4), "the corner pixel is the theme's background");
}

#[test]
fn at_l0_07_a_png_has_the_requested_size() {
    let png = capture::render_png(&mut app(), 400, 300, 1.0).unwrap();
    assert_eq!(png.get(..8), Some(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..]));
    assert_eq!(png.get(16..20), Some(&400u32.to_be_bytes()[..]));
    assert_eq!(png.get(20..24), Some(&300u32.to_be_bytes()[..]));
}

#[test]
fn absurd_sizes_are_refused_not_allocated() {
    for (w, h, ppp) in [(0, 10, 1.0), (10, 0, 1.0), (u32::MAX, u32::MAX, 1.0), (100, 100, f32::NAN), (100, 100, 0.0), (100, 100, 1e9)] {
        assert!(capture::render(&mut app(), w, h, ppp).is_err(), "{w}x{h}@{ppp}");
    }
}

#[test]
fn ui_screenshot_writes_below_the_write_root_only() {
    let dir = std::env::temp_dir().join(format!("nc-us07-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = app().with_write_root(dir.clone());
    let out = app.run_command(UI_SCREENSHOT, &json!({"path": "shot.png", "width": 320, "height": 200})).unwrap();
    assert_eq!(out["width"], 320);
    assert!(std::fs::metadata(dir.join("shot.png")).unwrap().len() > 100);
    for bad in ["../escape.png", "/etc/escape.png", "sub/../../x.png", "", "a\0b.png"] {
        assert!(app.run_command(UI_SCREENSHOT, &json!({ "path": bad })).is_err(), "{bad:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ui_screenshot_without_a_write_root_is_refused() {
    assert!(app().run_command(UI_SCREENSHOT, &json!({"path": "x.png"})).is_err());
}

#[test]
fn the_ui_commands_cover_the_app_window_feature_row() {
    let mut registry = Registry::builtin();
    assert!(!notecraft_engine::catalog::covered(&registry).iter().any(|(f, ok)| *f == "F-UI-01" && *ok));
    register_commands(&mut registry).unwrap();
    assert!(notecraft_engine::catalog::covered(&registry).iter().any(|(f, ok)| *f == "F-UI-01" && *ok));
    assert!(register_commands(&mut registry).is_err(), "registering twice is refused, not ignored");
}
