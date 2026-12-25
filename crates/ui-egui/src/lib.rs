//! NoteCraft user interface (layer L6), built on egui. It draws the engine's state and turns
//! user input into engine commands; it holds no document logic of its own.
//!
//! US-L0-07: the empty state ("Open or create a workspace"), the `ui.*` commands, off-screen
//! capture without a window or GPU, and the desktop window. US-L0-09: the control channel
//! (loopback server, token) and the host that answers its requests on the window thread.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod app;
mod attachments;
mod b64;
pub mod capture;
mod clipboard;
mod commands;
mod conflicts;
mod control;
mod desktop;
mod drive;
mod editor;
mod error;
mod highlight;
mod host;
pub mod keymap;
mod links;
mod metrics;
mod palette;
mod parity;
mod pictures;
#[cfg(not(target_arch = "wasm32"))]
pub mod prefs;
mod reorder;
mod shell;
mod shortcut;
mod shortcuts;
mod slash;
mod source;
mod spoken;
mod structure;
mod tables;
mod theme;
mod tree;
mod watch;
mod welcome;

pub use app::{EMPTY_STATE_TITLE, NotecraftApp};
pub use attachments::{Opener, Pick};
pub use clipboard::RichClipboard;
pub use commands::{
    UI_ADD_FILE, UI_BLOCK_MENU, UI_CLICK, UI_CONFLICTS, UI_CREATE_WORKSPACE, UI_FOCUS_NEXT, UI_FOCUS_PREVIOUS, UI_INSPECT, UI_KEY, UI_LINK_MENU,
    UI_OPEN_PAGE, UI_OPEN_SAMPLE, UI_OPEN_WORKSPACE, UI_PALETTE, UI_SCREENSHOT, UI_SET_THEME, UI_SHORTCUTS, UI_SIDEBAR, UI_SLASH_MENU,
    UI_SOURCE_MODE, UI_TEXT, UI_TOGGLE_BLOCK, UI_TRASH, register_commands,
};
pub use control::{ControlConfig, ControlServer, default_token_dir};
pub use desktop::{DesktopOptions, run_desktop, run_desktop_with};
pub use error::UiError;
pub use host::{ControlHost, UI_LOCK_WAIT};
pub use metrics::Metrics;
pub use parity::coverage;
pub use shell::ShellLayout;
pub use theme::{Drawn, KeepTheme, ThemeChoice};
#[cfg(not(target_arch = "wasm32"))]
pub use watch::disk_watcher;
pub use watch::{Waker, WatcherFactory};
