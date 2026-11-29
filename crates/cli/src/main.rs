//! `notecraft`: the command-line binary. All behaviour is in the library (`notecraft_cli::run`).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::ffi::OsString;
use std::process::ExitCode;

fn main() -> ExitCode {
    // A panic never prints Rust's report or exits with 101: `run` turns it into an error object.
    std::panic::set_hook(Box::new(|_| {}));
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let code = notecraft_cli::run(notecraft_cli::Config::builtin(), &args, &mut std::io::stdout().lock(), &mut std::io::stderr().lock());
    ExitCode::from(code)
}
