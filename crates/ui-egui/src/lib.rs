//! NoteCraft user interface (layer L6), built on egui. It draws the engine's state and turns
//! user input into engine commands; it holds no document logic of its own.
//!
//! US-L0-07: the empty state ("Open or create a workspace"), the `ui.*` commands, off-screen
//! capture without a window or GPU, and the desktop window. US-L0-09: the control channel
//! (loopback server, token) and the host that answers its requests on the window thread.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod app;
pub mod capture;
mod commands;
mod control;
mod desktop;
mod error;
mod host;
mod parity;

pub use app::{EMPTY_STATE_TITLE, NotecraftApp};
pub use commands::{UI_CREATE_WORKSPACE, UI_INSPECT, UI_OPEN_WORKSPACE, UI_SCREENSHOT, register_commands};
pub use control::{ControlConfig, ControlServer, default_token_dir};
pub use desktop::{DesktopOptions, run_desktop, run_desktop_with};
pub use error::UiError;
pub use host::{ControlHost, UI_LOCK_WAIT};
pub use parity::coverage;
