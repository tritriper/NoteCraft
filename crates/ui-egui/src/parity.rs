//! Parity coverage over both surfaces (SPEC §13): the headless registry and the off-screen UI session.

use notecraft_engine::Registry;
use notecraft_engine::catalog::{Coverage, coverage as catalog_coverage};

use crate::app::NotecraftApp;
use crate::commands::register_commands;

/// Each catalog row's standing: headless ids against the builtin registry, `ui.*` ids against an
/// off-screen window session (registered and enabled there). A window that cannot be set up
/// (a duplicate id) covers no `ui.*` row.
pub fn coverage() -> Vec<Coverage> {
    let headless = Registry::builtin();
    let mut registry = headless.clone();
    let ui_ok = register_commands(&mut registry).is_ok();
    let app = NotecraftApp::new(registry);
    catalog_coverage(&headless, &|id| ui_ok && app.command_enabled(id))
}
