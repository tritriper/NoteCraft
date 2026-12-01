//! Off-screen screenshot of the empty state; opens no window and needs no GPU.
//!
//! `cargo run -p notecraft-ui-egui --example screenshot -- out.png [--dark]`
use std::process::ExitCode;

use notecraft_engine::Registry;
use notecraft_ui_egui::{NotecraftApp, capture, register_commands};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.iter().find(|a| !a.starts_with("--")) else {
        eprintln!("usage: screenshot OUT.png [--dark]");
        return ExitCode::from(2);
    };
    let mut registry = Registry::builtin();
    if let Err(e) = register_commands(&mut registry) {
        eprintln!("screenshot: {e}");
        return ExitCode::FAILURE;
    }
    let mut app = NotecraftApp::new(registry);
    app.set_dark(args.iter().any(|a| a == "--dark"));
    let written =
        capture::render_png(&mut app, 960, 640, 1.0).map_err(|e| e.to_string()).and_then(|png| std::fs::write(path, png).map_err(|e| e.to_string()));
    match written {
        Ok(()) => {
            println!("{path}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("screenshot: {e}");
            ExitCode::FAILURE
        }
    }
}
