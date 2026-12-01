//! The `notecraft` command line (app layer): `commands` lists the engine's commands, `run` runs
//! one of them against a workspace and `mcp` serves them to an agent over stdio. ADR 0009, 0010.
//!
//! Exit 0: stdout is exactly one JSON value. Exit 1: stderr is exactly one error object. Exit 2:
//! stderr is readable usage text. An unknown or invalid command never opens the workspace.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod args;
mod exec;
mod output;
mod params;

use std::ffi::OsString;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use notecraft_engine::{LOCK_WAIT, Registry};
use serde_json::json;

/// Exit code: the command ran and succeeded.
pub const EXIT_OK: u8 = 0;
/// Exit code: the command failed; stderr holds the error object.
pub const EXIT_FAILED: u8 = 1;
/// Exit code: the command line was not accepted; stderr holds readable text.
pub const EXIT_USAGE: u8 = 2;

/// What one invocation runs with: the commands and how long a write waits for another writer.
pub struct Config {
    pub registry: Registry,
    pub lock_wait: Duration,
}

impl Config {
    /// The engine's own commands and the default lock wait: what the shipped binary uses.
    pub fn builtin() -> Config {
        Config { registry: Registry::builtin(), lock_wait: LOCK_WAIT }
    }
}

/// One invocation (`args` without the program name). Never panics; returns 0, 1 or 2.
pub fn run(config: Config, args: &[OsString], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let caught = catch_unwind(AssertUnwindSafe(|| exec::invoke(config, args, &mut *stdout, &mut *stderr)));
    match caught {
        Ok(code) => code,
        Err(_) => {
            let error = json!({
                "code": "io",
                "message": "internal error: the command line stopped unexpectedly",
                "details": { "reason": "internal" },
            });
            output::write_error(stderr, &error);
            EXIT_FAILED
        }
    }
}
