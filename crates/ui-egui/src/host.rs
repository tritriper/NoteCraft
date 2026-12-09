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
use notecraft_engine::{Actor, CmdError, CmdResult, ErrorCode, Session};
use serde_json::{Value, json};

use crate::app::NotecraftApp;
use crate::control::{ControlConfig, ControlServer};
use crate::error::UiError;

/// How long a command run on the window thread waits for another writer.
pub const UI_LOCK_WAIT: Duration = Duration::from_millis(200);
/// Most requests answered in one `poll`, so a flood cannot hold a frame.
const POLL_BATCH: usize = 16;

/// Methods of the control channel that arrive with a later story (commands.md §9.2).
const NOT_IMPLEMENTED: [&str; 4] = ["workspace.inspect", "ui.click", "ui.key", "ui.text"];

/// The app's session and window state, and the control channel that drives them.
pub struct ControlHost {
    app: NotecraftApp,
    session: Session,
    channel: Option<(ControlServer, Receiver<ControlRequest>)>,
}

impl ControlHost {
    pub fn new(app: NotecraftApp, mut session: Session) -> ControlHost {
        session.set_lock_wait(UI_LOCK_WAIT);
        ControlHost { app, session, channel: None }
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
        if id.split_once('.').is_some_and(|(area, _)| area == "ui") { self.app.run_command(id, params) } else { self.session.run(id, params, actor) }
    }

    /// One request of the control channel (its actor is `control`): the methods of commands.md §9.2,
    /// else a command id.
    pub fn handle(&mut self, method: &str, params: &Value) -> CmdResult {
        if NOT_IMPLEMENTED.contains(&method) {
            return Err(CmdError::new(ErrorCode::Disabled, format!("{method} is not available yet: it arrives with a later story"))
                .with_detail("reason", "notImplemented"));
        }
        match method {
            "engine.commands" => Ok(json!({ "commands": self.session.registry().list().iter().map(|c| c.to_json()).collect::<Vec<_>>() })),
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

    /// Answers the requests the server has queued (at most a batch); how many were answered.
    pub fn poll(&mut self) -> usize {
        let mut queued = Vec::new();
        if let Some((_, rx)) = &self.channel {
            while queued.len() < POLL_BATCH {
                match rx.try_recv() {
                    Ok(req) => queued.push(req),
                    Err(_) => break,
                }
            }
        }
        let answered = queued.len();
        for req in queued {
            req.started.store(true, Ordering::Relaxed);
            // A panic in a handler is an error reply, never the end of the window.
            let outcome = catch_unwind(AssertUnwindSafe(|| self.handle(&req.method, &req.params))).unwrap_or_else(|_| Err(CmdError::internal()));
            let reply = match outcome {
                Ok(result) => json!({ "ok": true, "result": result }),
                Err(e) => json!({ "ok": false, "error": e.to_json() }),
            };
            let _ = req.reply.send(reply);
        }
        answered
    }
}
