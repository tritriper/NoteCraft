//! US-L0-13 (spec gate-1.8): `ui.*` features count toward parity when the off-screen UI session
//! registers and enables their commands; the rising floor counts both surfaces.

use notecraft_engine::Registry;
use notecraft_engine::catalog::{ROWS, covered};
use notecraft_ui_egui::{NotecraftApp, UI_CREATE_WORKSPACE, UI_SCREENSHOT, coverage, register_commands};

/// Covered catalog rows over both surfaces. The story that covers more rows raises it in the same
/// change (SPEC §13); lowering it is never the fix for a failure.
const COVERED_FLOOR: usize = 15;

// AT-L0-13-c
#[test]
fn at_l0_13_c_the_covered_rows_of_both_surfaces_never_drop_below_the_floor() {
    let now = coverage().iter().filter(|c| c.covered).count();
    assert!(now >= COVERED_FLOOR, "{now} covered rows, the floor is {COVERED_FLOOR}");
}

#[test]
fn ui_rows_join_the_same_total_and_exceed_the_headless_count() {
    let both = coverage();
    assert_eq!(both.len(), ROWS.len());
    let headless = covered(&Registry::builtin()).iter().filter(|(_, ok)| *ok).count();
    assert!(both.iter().filter(|c| c.covered).count() > headless);
    assert!(both.iter().any(|c| c.covered && c.ui_only));
}

#[test]
fn a_window_command_enables_only_when_registered_and_runnable() {
    let bare = NotecraftApp::new(Registry::builtin());
    assert!(!bare.command_enabled(UI_SCREENSHOT), "not registered");
    let mut registry = Registry::builtin();
    register_commands(&mut registry).unwrap();
    let app = NotecraftApp::new(registry);
    assert!(app.command_enabled(UI_SCREENSHOT));
    assert!(!app.command_enabled(UI_CREATE_WORKSPACE), "answers `not available yet`, so it is not covered");
}
