//! US-L1-27: light, dark and high-contrast themes.
use craft_theme::{Rgba, contrast_ratio};
use egui::{Color32, Event, Key};
use egui_kittest::kittest::Queryable;
use notecraft_ui_egui::{ThemeChoice, prefs};
use serde_json::json;

use crate::editor::Page;
use crate::shell::Scratch;

fn ratio(a: Color32, b: Color32) -> f64 {
    let rgba = |c: Color32| Rgba::rgb(c.r(), c.g(), c.b());
    contrast_ratio(rgba(a), rgba(b))
}

/// Tells the window what the system's theme is, as the toolkit does.
fn system(p: &mut Page, dark: bool) {
    p.h.input_mut().system_theme = Some(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    p.h.run();
}

fn set(p: &mut Page, theme: &str) {
    p.h.state_mut().run_command("ui.setTheme", &json!({ "theme": theme })).unwrap();
    p.h.run();
}

#[test]
fn at_l1_27_a_text_reaches_4_5_and_controls_3_in_each_theme() {
    let mut p = Page::new("th-contrast", "a\n");
    let mut failed = Vec::new();
    for theme in ThemeChoice::ALL {
        for dark in [false, true] {
            system(&mut p, dark);
            set(&mut p, theme.name());
            for d in p.h.state().contrasts() {
                let (got, want) = (ratio(d.colour, d.on), if d.text { 4.5 } else { 3.0 });
                if got < want {
                    failed.push(format!("{} (system dark: {dark}): {} {got:.2} < {want}", theme.name(), d.what));
                }
            }
            // The toolkit draws its own controls with these colours.
            let v = p.h.ctx.global_style().visuals.clone();
            let text = v.text_color();
            for (what, fill) in [("field", v.extreme_bg_color), ("button", v.widgets.inactive.weak_bg_fill), ("window", v.window_fill)] {
                assert!(ratio(text, fill) >= 4.5, "{what} in {}", theme.name());
            }
            assert_eq!(v.dark_mode, luminous(text), "the style in use is that of the theme");
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

fn luminous(c: Color32) -> bool {
    ratio(c, Color32::BLACK) > ratio(c, Color32::WHITE)
}

#[test]
fn the_window_follows_the_system_until_a_theme_is_chosen() {
    let mut p = Page::new("th-system", "a\n");
    let dark = |p: &Page| !luminous(p.h.state().background());
    system(&mut p, true);
    assert!(dark(&p));
    system(&mut p, false);
    assert!(!dark(&p));
    set(&mut p, "dark");
    assert!(dark(&p), "whatever the system is");
    let standard = p.h.state().contrasts();
    system(&mut p, true);
    set(&mut p, "highContrast");
    assert!(dark(&p), "high contrast is dark on a dark system");
    let least = |d: &[notecraft_ui_egui::Drawn]| d.iter().map(|d| ratio(d.colour, d.on)).fold(f64::MAX, f64::min);
    assert!(least(&p.h.state().contrasts()) > least(&standard));
    assert!(p.h.state_mut().run_command("ui.setTheme", &json!({ "theme": "pink" })).is_err());
    assert_eq!(p.h.state().theme(), ThemeChoice::HighContrast);
}

#[test]
fn a_theme_is_chosen_in_the_palette_and_kept_for_the_next_launch() {
    let scratch = Scratch::new("th-kept");
    let place = || craft_settings::Location::Dir(scratch.0.clone());
    let mut p = Page::new("th-palette", "a\n");
    p.h.state_mut().set_prefs(prefs::open(place()));
    p.h.state_mut().run_command("ui.palette", &json!({ "mode": "commands" })).unwrap();
    p.h.run();
    p.h.event(Event::Text("theme dark".to_owned()));
    p.h.run();
    p.key(Key::Enter);
    assert_eq!(p.h.state().theme(), ThemeChoice::Dark);
    p.h.get_by_label("Theme: dark");
    assert_eq!(prefs::open(place()).theme, ThemeChoice::Dark);
    // A name of a later version, or a broken file, is the system's theme; the app starts.
    let file = scratch.0.join("config.toml");
    std::fs::write(&file, std::fs::read_to_string(&file).unwrap().replace("dark", "sepia")).unwrap();
    assert_eq!(prefs::open(place()).theme, ThemeChoice::System);
    std::fs::write(&file, "theme = [").unwrap();
    let kept = prefs::open(place());
    assert_eq!(kept.theme, ThemeChoice::System);
    assert!(kept.problem.is_some());
}
