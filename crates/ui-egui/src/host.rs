//! The window thread's side of the control channel: it owns the app's session and window state,
//! answers the requests the server queued, and runs the window's own commands. Nothing here needs
//! a window, so the channel is testable headless. The UI thread never waits on the workspace lock
//! for long: the session's wait is short (`UI_LOCK_WAIT`) and a busy lock answers `disabled`
//! (`locked`), the same reply a CLI process gets after its wait.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use craft_control::ControlRequest;
use notecraft_engine::{Actor, CmdError, CmdResult, Session};
use serde_json::{Value, json};

use crate::app::NotecraftApp;
use crate::commands::{UI_CLICK, UI_INSPECT, UI_KEY, UI_TEXT};
use crate::control::{ControlConfig, ControlServer};
use crate::error::UiError;

/// How long a command run on the window thread waits for another writer.
pub const UI_LOCK_WAIT: Duration = Duration::from_millis(200);
/// Most requests answered in one `poll`, so a flood cannot hold a frame.
const POLL_BATCH: usize = 16;

/// Methods that read what the window shows, so they wait for a frame that shows it.
const READS_WINDOW: [&str; 4] = [UI_INSPECT, UI_CLICK, UI_KEY, UI_TEXT];

/// The app's session and window state, and the control channel that drives them.
pub struct ControlHost {
    app: NotecraftApp,
    channel: Option<(ControlServer, Receiver<ControlRequest>)>,
    /// A request that waits for the window to be drawn.
    waiting: Option<ControlRequest>,
}

impl ControlHost {
    pub fn new(mut app: NotecraftApp, mut session: Session) -> ControlHost {
        session.set_lock_wait(UI_LOCK_WAIT);
        app.attach_session(session);
        ControlHost { app, channel: None, waiting: None }
    }

    /// Starts the control channel. A port in use is an error naming it.
    pub fn listen(&mut self, config: &ControlConfig) -> Result<(), UiError> {
        self.channel = Some(ControlServer::start(config)?);
        Ok(())
    }

    /// The port the channel listens on (`None` before `listen`).
    pub fn port(&self) -> Option<u16> {
        self.channel.as_ref().map(|(s, _)| s.port())
    }

    /// The token file of the channel.
    pub fn token_path(&self) -> Option<std::path::PathBuf> {
        self.channel.as_ref().map(|(s, _)| s.token_path().to_path_buf())
    }

    pub fn app_mut(&mut self) -> &mut NotecraftApp {
        &mut self.app
    }

    /// Whether a control channel is listening.
    pub fn listening(&self) -> bool {
        self.channel.is_some()
    }

    /// Runs a command by id for the app itself (its menus, shortcuts and panels).
    pub fn execute(&mut self, id: &str, params: &Value) -> CmdResult {
        self.execute_as(id, params, &Actor::app())
    }

    /// Runs a command by id for `actor`: `ui.*` in the window, everything else in the session.
    fn execute_as(&mut self, id: &str, params: &Value, actor: &Actor) -> CmdResult {
        self.app.run_as(id, params, actor)
    }

    /// One request of the control channel (its actor is `control`): the methods of commands.md §9.2,
    /// else a command id.
    pub fn handle(&mut self, method: &str, params: &Value) -> CmdResult {
        match method {
            "engine.commands" => Ok(json!({ "commands": self.app.session().registry().list().iter().map(|c| c.to_json()).collect::<Vec<_>>() })),
            "engine.execute" => {
                let object = params.as_object().ok_or_else(|| CmdError::invalid(None, "engine.execute takes an object"))?;
                let command = object
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| CmdError::invalid(Some("command"), "engine.execute needs a string `command`"))?;
                let inner = object.get("params").cloned().unwrap_or_else(|| json!({}));
                if !inner.is_object() {
                    return Err(CmdError::invalid(Some("params"), "`params` must be an object"));
                }
                self.execute_as(command, &inner, &Actor::control())
            }
            other => self.execute_as(other, params, &Actor::control()),
        }
    }

    /// One frame of the window: answers the channel, then draws the app.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        if self.listening() {
            // Requests are answered on this thread, between frames (never from the server thread).
            let live = self.app.live.clone();
            live.enter(ui.ctx());
            self.poll();
            live.leave();
        }
        self.app.ui(ui);
    }

    /// Answers the requests the server has queued (at most a batch); how many were answered. In a
    /// window, a request that must see what those before it did stays for a later frame.
    pub fn poll(&mut self) -> usize {
        let mut answered = 0;
        while answered < POLL_BATCH {
            let next = self.waiting.take().or_else(|| self.channel.as_ref().and_then(|(_, rx)| rx.try_recv().ok()));
            let Some(req) = next else { break };
            if self.app.live.must_wait(reads_window(&req.method, &req.params)) {
                self.waiting = Some(req);
                break;
            }
            req.started.store(true, Ordering::Relaxed);
            // A panic in a handler is an error reply, never the end of the window.
            let outcome = catch_unwind(AssertUnwindSafe(|| self.handle(&req.method, &req.params))).unwrap_or_else(|_| Err(CmdError::internal()));
            let reply = match outcome {
                Ok(result) => json!({ "ok": true, "result": result }),
                Err(e) => json!({ "ok": false, "error": e.to_json() }),
            };
            if !reads_window(&req.method, &req.params) {
                self.app.live.changed();
            }
            let _ = req.reply.send(reply);
            answered += 1;
        }
        answered
    }
}

/// Whether the request reads the window, by its own name or through `engine.execute`.
fn reads_window(method: &str, params: &Value) -> bool {
    let id = if method == "engine.execute" { params.get("command").and_then(Value::as_str).unwrap_or_default() } else { method };
    READS_WINDOW.contains(&id)
}
