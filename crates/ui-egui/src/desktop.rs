//! The desktop window (eframe). A start that fails (no display, no usable graphics) is an error
//! for the caller to print, never a crash.

use std::path::PathBuf;
use std::time::Duration;

use crate::app::NotecraftApp;
use crate::commands::register_commands;
use crate::control::ControlConfig;
use crate::error::UiError;
use crate::host::ControlHost;
use notecraft_engine::{Registry, Session};

/// How often a window with a control channel looks for requests when nothing else repaints it.
const CONTROL_TICK: Duration = Duration::from_millis(50);

struct Window(ControlHost);

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.0.listening() {
            // Requests are answered on this thread, between frames (never from the server thread).
            self.0.poll();
            ui.ctx().request_repaint_after(CONTROL_TICK);
        }
        self.0.app_mut().ui(ui);
    }
}

/// What the window starts with.
#[derive(Debug, Clone, Default)]
pub struct DesktopOptions {
    /// Listen for the control channel (`notecraft --control PORT`).
    pub control: Option<ControlConfig>,
    /// The folder `ui.screenshot` may write below.
    pub write_root: Option<PathBuf>,
}

/// Opens the window and runs it until it is closed.
pub fn run_desktop() -> Result<(), UiError> {
    run_desktop_with(DesktopOptions::default())
}

/// [`run_desktop`] with options. The control channel is bound before the window opens, so a port
/// in use is reported at once and no window appears.
pub fn run_desktop_with(options: DesktopOptions) -> Result<(), UiError> {
    let mut registry = Registry::builtin();
    register_commands(&mut registry).map_err(|e| UiError::new(e.to_string()))?;
    let mut app = NotecraftApp::new(registry.clone());
    #[cfg(not(target_arch = "wasm32"))]
    app.set_folder_watcher(Box::new(crate::watch::disk_watcher));
    if let Some(root) = options.write_root {
        app = app.with_write_root(root);
    }
    let mut host = ControlHost::new(app, Session::new(registry));
    if let Some(config) = &options.control {
        host.listen(config)?;
    }
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("NoteCraft").with_inner_size([960.0, 640.0]),
        ..eframe::NativeOptions::default()
    };
    // Starting can panic inside a graphics driver; that is reported as a start error too.
    let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        eframe::run_native("NoteCraft", native, Box::new(move |_cc| Ok(Box::new(Window(host)))))
    }));
    match started {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(start_error(&e.to_string())),
        Err(_) => Err(start_error("the graphics driver stopped unexpectedly")),
    }
}

fn start_error(why: &str) -> UiError {
    UiError::new(format!(
        "the window could not start: {why}. Check that a display and a graphics driver (or a software one such as Mesa llvmpipe) are available; `notecraft run` and `notecraft mcp` need neither."
    ))
}
