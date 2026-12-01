//! The desktop window (eframe). A start that fails (no display, no usable graphics) is an error
//! for the caller to print, never a crash.

use crate::app::NotecraftApp;
use crate::commands::register_commands;
use crate::error::UiError;
use notecraft_engine::Registry;

struct Window(NotecraftApp);

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.0.ui(ui);
    }
}

/// Opens the window and runs it until it is closed.
pub fn run_desktop() -> Result<(), UiError> {
    let mut registry = Registry::builtin();
    register_commands(&mut registry).map_err(|e| UiError::new(e.to_string()))?;
    let app = NotecraftApp::new(registry);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("NoteCraft").with_inner_size([960.0, 640.0]),
        ..eframe::NativeOptions::default()
    };
    // Starting can panic inside a graphics driver; that is reported as a start error too.
    let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        eframe::run_native("NoteCraft", options, Box::new(move |_cc| Ok(Box::new(Window(app)))))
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
