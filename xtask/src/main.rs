//! `cargo xtask`: NoteCraft's workspace checks.
//!
//! `cargo xtask ci` runs every gate the CI runs, in order, and keeps going after a failure so
//! the summary shows them all: `fmt`, `clippy`, `test`, `assets`, `layers`, `lints`, `wasm`, `parity`, `bench`.
//! Each gate is also its own subcommand (`cargo xtask layers`).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod assets;
mod bench;
mod corpus;
mod fuzz;
use corpus::Sink as _;
mod instr;
mod layers;
mod lints;
mod parity;
mod pathological;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

/// Crates `cargo xtask wasm` builds for the browser: everything below the MCP server, the CLI
/// and the UI (which get their own web shell with US-L0-07).
const WASM_CRATES: &[&str] = &["notecraft-model", "notecraft-md", "notecraft-query", "notecraft-store", "notecraft-search", "notecraft-engine"];
const WASM_TARGET: &str = "wasm32-unknown-unknown";

/// Exit code for a command line xtask does not accept.
const USAGE_ERROR: u8 = 2;

const USAGE: &str = "\
Usage: cargo xtask <command>

Commands:
  ci       Run every check below, in this order, and print a summary
  fmt      cargo fmt --all --check
  clippy   cargo clippy --workspace --all-targets -- -D warnings
  test     cargo test --workspace
  assets   Every asset file has a row in ATTRIBUTION.md
  layers   Crates depend only on lower layers; nothing below ui-egui uses a UI toolkit
  lints    Every crate root denies unwrap/expect/panic/…; the workspace forbids unsafe code
  wasm     cargo check --target wasm32-unknown-unknown on the non-UI library crates
  parity   Regenerate docs/parity-checklist.md from the engine catalog; `parity --check` only compares
  gen-corpus --size S|M|L [--pages N --rows N] [--seed N] (--out DIR | --hash)
           Write a deterministic synthetic workspace (S: 100 pages; M: 10,000 pages and a 10,000-row database; L: 100,000 rows)
  fuzz [--seconds N] [--seed S]
           Fuzz the Markdown, front matter, manifest and journal readers (60 s unless told otherwise)
  bench    Run the benchmarks on corpus S; `--check` fails over xtask/bench-baseline.json (10 % for folding,
           parsing and search, 15 % otherwise), `--update` rewrites it, `--search` times 10,000 pages
  help     Print this help
";

type Check = fn(&Path) -> Result<(), String>;

/// The checks, in the order `ci` runs them.
const CHECKS: &[(&str, Check)] = &[
    ("fmt", fmt),
    ("clippy", clippy),
    ("test", test),
    ("assets", assets::run),
    ("layers", layers::run),
    ("lints", lints::run),
    ("wasm", wasm),
    ("parity", parity_check),
    ("bench", bench_check),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Run by `bench` under valgrind.
    if let [command, probe] = args.as_slice()
        && command == "bench-probe"
    {
        let extra = std::env::var("XTASK_BENCH_REGRESS_PERCENT").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        return match instr::probe(probe, extra) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => usage_error(&e),
        };
    }
    if let Some((first, rest)) = args.split_first()
        && (first == "gen-corpus" || first == "bench" || first == "fuzz")
    {
        return if first == "fuzz" { fuzz_command(rest) } else { tool_command(first, rest) };
    }
    let command = match args.as_slice() {
        [] => return usage_error("no command given"),
        [one] => one.as_str(),
        [p, flag] if p == "parity" && flag == "--check" => "parity",
        [_, extra, ..] => return usage_error(&format!("unexpected argument `{extra}`")),
    };
    if matches!(command, "help" | "-h" | "--help") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let root = match workspace_root() {
        Ok(root) => root,
        Err(e) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
    };
    if command == "parity" {
        return match parity::run(&root, args.len() == 2) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("xtask parity: FAILED\n{e}");
                ExitCode::FAILURE
            }
        };
    }
    if command == "ci" {
        return ci(&root);
    }
    match CHECKS.iter().find(|(name, _)| *name == command) {
        Some((name, check)) => match check(&root) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("xtask {name}: FAILED\n{e}");
                ExitCode::FAILURE
            }
        },
        None => usage_error(&format!("unknown command `{command}`")),
    }
}

fn usage_error(message: &str) -> ExitCode {
    eprintln!("xtask: {message}\n\n{USAGE}");
    ExitCode::from(USAGE_ERROR)
}

/// The workspace root: the parent of this crate's directory.
fn workspace_root() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf).ok_or_else(|| "cannot find the workspace root above xtask/".to_owned())
}

/// Runs every check, keeps going after a failure, prints a summary table.
fn ci(root: &Path) -> ExitCode {
    let mut results = Vec::with_capacity(CHECKS.len());
    for (name, check) in CHECKS {
        println!("\n==> xtask {name}");
        let start = Instant::now();
        let result = check(root);
        if let Err(e) = &result {
            eprintln!("xtask {name}: FAILED\n{e}");
        }
        results.push((*name, result.is_ok(), start.elapsed().as_secs_f64()));
    }
    println!("\n| check  | result | seconds |\n|--------|--------|---------|");
    for (name, ok, secs) in &results {
        println!("| {name:<6} | {:<6} | {secs:>7.1} |", if *ok { "PASS" } else { "FAIL" });
    }
    let failed: Vec<&str> = results.iter().filter(|(_, ok, _)| !ok).map(|(name, _, _)| *name).collect();
    if failed.is_empty() {
        println!("\nxtask ci: all {} checks passed", results.len());
        ExitCode::SUCCESS
    } else {
        eprintln!("\nxtask ci: {} check(s) failed: {}", failed.len(), failed.join(", "));
        ExitCode::FAILURE
    }
}

/// The cargo that runs xtask (`CARGO`, set by `cargo run`), so nested builds use the same toolchain.
fn cargo() -> OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"))
}

/// Runs `cargo <args>` in the workspace root; a non-zero exit is an error naming the command.
fn run_cargo(root: &Path, args: &[&str]) -> Result<(), String> {
    let status = Command::new(cargo()).current_dir(root).args(args).status().map_err(|e| format!("cannot run `cargo {}`: {e}", args.join(" ")))?;
    if status.success() { Ok(()) } else { Err(format!("`cargo {}` failed ({status})", args.join(" "))) }
}

fn fmt(root: &Path) -> Result<(), String> {
    run_cargo(root, &["fmt", "--all", "--check"])
}

fn clippy(root: &Path) -> Result<(), String> {
    run_cargo(root, &["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"])
}

fn test(root: &Path) -> Result<(), String> {
    run_cargo(root, &["test", "--workspace"])
}

fn wasm(root: &Path) -> Result<(), String> {
    let mut args = vec!["check", "--target", WASM_TARGET];
    for krate in WASM_CRATES {
        args.extend(["-p", krate]);
    }
    run_cargo(root, &args).map_err(|e| {
        format!("{e}\nhint: rust-toolchain.toml requests the {WASM_TARGET} target; if it is missing, run `rustup target add {WASM_TARGET}`")
    })
}

fn parity_check(root: &Path) -> Result<(), String> {
    parity::run(root, true)
}

fn bench_check(root: &Path) -> Result<(), String> {
    bench::run(root, &bench::Options { check: true, update: false, baseline: None, search: false })
}

fn fuzz_command(args: &[String]) -> ExitCode {
    let (mut seconds, mut seed) = (60u64, 1u64);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let slot = match arg.as_str() {
            "--seconds" => &mut seconds,
            "--seed" => &mut seed,
            _ => return usage_error(&format!("unexpected argument `{arg}`")),
        };
        let Some(value) = it.next().and_then(|v| v.parse().ok()) else { return usage_error(&format!("`{arg}` needs a number")) };
        *slot = value;
    }
    let result = workspace_root().and_then(|root| fuzz::run(&root, seed, Duration::from_secs(seconds)));
    match result {
        Ok(shares) => {
            for share in &shares {
                println!("{share}");
            }
            let cases: u64 = shares.iter().map(|s| s.cases).sum();
            println!("xtask fuzz: {cases} cases in {seconds} s with seed {seed}, no failure");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("xtask fuzz: FAILED\n{e}");
            ExitCode::FAILURE
        }
    }
}

/// `gen-corpus` and `bench`, which take options.
fn tool_command(name: &str, args: &[String]) -> ExitCode {
    let mut size = None;
    let (mut pages, mut rows, mut seed, mut out, mut baseline) = (None, None, 1u64, None, None);
    let (mut check, mut update, mut hash, mut search) = (false, false, false, false);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("`{arg}` needs a value"));
        let parsed: Result<(), String> = match (name, arg.as_str()) {
            ("gen-corpus", "--size") => value().map(|v| size = Some(v)),
            ("gen-corpus", "--pages") => value().and_then(|v| v.parse().map(|n| pages = Some(n)).map_err(|_| format!("bad --pages `{v}`"))),
            ("gen-corpus", "--rows") => value().and_then(|v| v.parse().map(|n| rows = Some(n)).map_err(|_| format!("bad --rows `{v}`"))),
            ("gen-corpus", "--seed") => value().and_then(|v| v.parse().map(|n| seed = n).map_err(|_| format!("bad --seed `{v}`"))),
            ("gen-corpus", "--out") => value().map(|v| out = Some(PathBuf::from(v))),
            ("gen-corpus", "--hash") => {
                hash = true;
                Ok(())
            }
            ("bench", "--baseline") => value().map(|v| baseline = Some(PathBuf::from(v))),
            ("bench", "--check") => {
                check = true;
                Ok(())
            }
            ("bench", "--search") => {
                search = true;
                Ok(())
            }
            ("bench", "--update") => {
                update = true;
                Ok(())
            }
            _ => Err(format!("unexpected argument `{arg}`")),
        };
        if let Err(e) = parsed {
            return usage_error(&e);
        }
    }
    let result = if name == "bench" {
        workspace_root().and_then(|root| bench::run(&root, &bench::Options { check, update, baseline, search }))
    } else {
        if out.is_some() == hash {
            return usage_error("gen-corpus needs --out DIR or --hash, not both");
        }
        let Some(base) = corpus::Spec::named(size.as_deref().unwrap_or("S")) else { return usage_error("--size is S, M or L") };
        let spec = corpus::Spec { pages: pages.unwrap_or(base.pages), rows: rows.unwrap_or(base.rows) };
        match &out {
            Some(out) => {
                let mut sink = corpus::DiskSink::new(out);
                corpus::generate(spec, seed, &mut sink).map(|()| println!("{}", sink.tally().line()))
            }
            None => {
                let mut sink = corpus::HashSink::default();
                corpus::generate(spec, seed, &mut sink).map(|()| println!("{}", sink.tally().line()))
            }
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask {name}: FAILED\n{e}");
            ExitCode::FAILURE
        }
    }
}
