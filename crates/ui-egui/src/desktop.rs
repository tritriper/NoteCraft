//! The desktop window (eframe). A start that fails (no display, no usable graphics) is an error
//! for the caller to print, never a crash.

use std::path::PathBuf;
use std::time::Duration;

use crate::app::NotecraftApp;
#[cfg(not(target_arch = "wasm32"))]
use crate::app::tr;
#[cfg(not(target_arch = "wasm32"))]
use crate::attachments::Pick;
use crate::commands::register_commands;
use crate::control::ControlConfig;
use crate::error::UiError;
use crate::host::ControlHost;
use notecraft_engine::{Registry, Session};

/// How often a window with a control channel looks for requests when nothing else repaints it.
const CONTROL_TICK: Duration = Duration::from_millis(50);

struct Window {
    host: ControlHost,
    #[cfg(not(target_arch = "wasm32"))]
    dialogs: craft_dialogs::Dialogs<()>,
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.host.listening() {
            // Requests are answered on this thread, between frames (never from the server thread).
            self.host.poll();
            ui.ctx().request_repaint_after(CONTROL_TICK);
        }
        self.host.app_mut().ui(ui);
        #[cfg(not(target_arch = "wasm32"))]
        self.file_dialogs(frame);
        #[cfg(target_arch = "wasm32")]
        let _ = frame;
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Window {
    /// Shows the file dialog the app asks for, and gives it the answer on a later frame.
    fn file_dialogs(&mut self, frame: &eframe::Frame) {
        use craft_dialogs::{Answer, FileDialog};
        for ((), answer) in self.dialogs.take_answers() {
            self.host.app_mut().picked(match answer {
                Answer::Paths(paths) => Ok(paths),
                Answer::Saved { path, .. } => Ok(vec![path]),
                Answer::Unavailable(why) => Err(why),
                Answer::Cancelled | Answer::Message(_) => Ok(Vec::new()),
            });
        }
        if let Some(pick) = self.host.app_mut().take_pick() {
            let dialog = match pick {
                Pick::Image => FileDialog::open_many().title(tr("Add images")).filter(tr("Images"), &["png", "jpg", "jpeg", "gif", "webp", "bmp"]),
                Pick::File => FileDialog::open_many().title(tr("Add files")),
                Pick::OpenFolder => FileDialog::folder().title(tr("Open the folder of a workspace")),
                Pick::NewFolder => FileDialog::folder().title(tr("Choose a folder for the new workspace")),
                Pick::SampleFolder => FileDialog::folder().title(tr("Choose where to put the sample workspace")),
            };
            self.dialogs.ask(dialog, ());
        }
        self.dialogs.show_pending(Some(frame));
    }
}

/// The system's clipboard, opened at its first use and kept: on some systems what was copied is
/// gone with it.
#[cfg(not(target_arch = "wasm32"))]
struct SystemClipboard(Option<arboard::Clipboard>);

#[cfg(not(target_arch = "wasm32"))]
impl SystemClipboard {
    fn open(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.0.is_none() {
            self.0 = arboard::Clipboard::new().ok();
        }
        self.0.as_mut()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::clipboard::RichClipboard for SystemClipboard {
    fn html(&mut self) -> Option<String> {
        self.open()?.get().html().ok()
    }

    fn text(&mut self) -> Option<String> {
        self.open()?.get_text().ok()
    }

    fn put(&mut self, html: &str, text: &str) -> bool {
        self.open().is_some_and(|c| c.set_html(html, Some(text)).is_ok())
    }
}

/// Opens a file with the program the system has for its kind.
#[cfg(not(target_arch = "wasm32"))]
fn open_with_system(path: &std::path::Path) -> Result<(), String> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    // The path is one argument: no shell reads it.
    let mut child = std::process::Command::new(program).arg(path).spawn().map_err(|e| format!("{program}: {e}"))?;
    // Waited for elsewhere, so that no ended process is left behind.
    drop(std::thread::spawn(move || child.wait()));
    Ok(())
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
    {
        app.set_folder_watcher(Box::new(crate::watch::disk_watcher));
        app.set_file_help(true, Box::new(open_with_system));
        app.set_clipboard(Box::new(SystemClipboard(None)));
        app.set_prefs(crate::prefs::open(craft_settings::Location::Auto));
    }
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
        eframe::run_native(
            "NoteCraft",
            native,
            Box::new(move |cc| {
                #[cfg(target_arch = "wasm32")]
                let _ = cc;
                #[cfg(not(target_arch = "wasm32"))]
                let ctx = cc.egui_ctx.clone();
                Ok(Box::new(Window {
                    host,
                    #[cfg(not(target_arch = "wasm32"))]
                    dialogs: craft_dialogs::Dialogs::new(craft_host::Wake::new(move || ctx.request_repaint())),
                }))
            }),
        )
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
