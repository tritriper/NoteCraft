//! NoteCraft user interface (layer L6), built on egui. It draws the engine's state and turns
//! user input into engine commands; it holds no document logic of its own.
//!
//! US-L0-07: the empty state ("Open or create a workspace"), the `ui.*` commands, off-screen
//! capture without a window or GPU, and the desktop window.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod app;
pub mod capture;
mod commands;
mod desktop;
mod error;

pub use app::{EMPTY_STATE_TITLE, NotecraftApp};
pub use commands::{UI_CREATE_WORKSPACE, UI_OPEN_WORKSPACE, UI_SCREENSHOT, register_commands};
pub use desktop::run_desktop;
pub use error::UiError;
