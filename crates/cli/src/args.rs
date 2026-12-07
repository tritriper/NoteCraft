//! The argument grammar (ADR 0009 #2): std only, over `OsString`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::output::{safe_os, safe_text};

/// A command line the program does not accept: the message is already escaped.
#[derive(Debug, PartialEq, Eq)]
pub struct Usage(pub String);

impl Usage {
    fn new(message: impl Into<String>) -> Usage {
        Usage(message.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    Main,
    Commands,
    Run,
    Mcp,
    App,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParamsSource {
    None,
    Inline(String),
    File(PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
pub struct RunArgs {
    pub id: String,
    pub params: ParamsSource,
    pub workspace: String,
    pub read_root: Option<PathBuf>,
    pub write_root: Option<PathBuf>,
}

/// `run --script FILE --workspace DIR` (commands.md 9.1.1).
#[derive(Debug, PartialEq, Eq)]
pub struct ScriptArgs {
    pub script: PathBuf,
    pub workspace: String,
    pub read_root: Option<PathBuf>,
    pub write_root: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct McpArgs {
    pub read_root: PathBuf,
    pub write_root: PathBuf,
    pub workspace: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ControlArgs {
    pub port: u16,
    pub write_root: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// The window with the control channel on 127.0.0.1.
    Control(ControlArgs),
    Version,
    Help(Topic),
    Commands {
        json: bool,
        query: Option<String>,
    },
    Run(RunArgs),
    Script(ScriptArgs),
    Mcp(McpArgs),
    App,
}

pub const MAIN_HELP: &str = "\
Usage: notecraft [<command>] [options]

With no command, notecraft opens the desktop window (same as `notecraft app`).

Commands:
  commands [--json] [--query TEXT]   List the commands and their parameters
  run <id> --workspace DIR [...]     Run one command and print its result as JSON
  run --script FILE --workspace DIR  Run the commands of a script in order, stopping at the first failure
  app                                Open the desktop window
  --control PORT [--automation-write-root DIR]
                                     Open the desktop window with the control channel on 127.0.0.1:PORT
  mcp --automation-read-root DIR --automation-write-root DIR [--workspace DIR]
                                     Serve the commands to an agent over stdio (MCP)

Options:
  -V, --version  Print the version and exit
  -h, --help     Print this help and exit

Exit codes: 0 success (one JSON value on stdout), 1 the command failed (one error
object on stderr), 2 the command line was not accepted.
";

pub const APP_HELP: &str = "\
Usage: notecraft app
       notecraft --control PORT [--automation-write-root DIR]

Opens the desktop window. It needs a display and a graphics driver; without them it exits with
status 1 and says why. The other commands need neither.

--control PORT also listens on 127.0.0.1:PORT (loopback only, no other port is tried; a port in
use exits 1 naming it). The per-launch token is written to PORT.token in the folder named by
NOTECRAFT_CONTROL_DIR, else notecraft/control in the user's data folder. A client's first line
must be an auth request (method auth, params.token). ui.screenshot writes below
--automation-write-root only; without it the command is refused.
";

pub const COMMANDS_HELP: &str = "\
Usage: notecraft commands [--json] [--query TEXT]

Lists the commands. With --json, one JSON array with each command's id, label, location,
shortcut, params schema and whether it changes the workspace. --query keeps the commands
whose id or label contains TEXT, ignoring case.
";

pub const RUN_HELP: &str = "\
Usage: notecraft run <id> --workspace DIR [--params JSON | --params-file FILE]
                     [--automation-read-root DIR] [--automation-write-root DIR]
       notecraft run --script FILE --workspace DIR [--automation-read-root DIR] [--automation-write-root DIR]

Runs one command and prints its result as one JSON value. --workspace is required; it is the project folder
(or its notecraft/ folder); without the root options the run reads and writes only there.
Params are at most 16 MiB; without them the command gets {}. For workspace.create and
workspace.open, params.path defaults to --workspace and must name the same folder if given.

--script runs {\"commands\": [{\"command\": ID, \"params\": {...}}, ...]} in order, each step as its own
command (its own transaction and undo step). Every step is checked first (the command exists, is
not a workspace.create, open or close, and its params fit the schema); a problem there is exit 2
and nothing runs. Success prints {\"results\": [...]}. A step that fails ends the run with exit 1:
stdout is {\"results\": [the earlier results], \"failedStep\": N} (N counts from 1) and stderr is the
error object with details.step and details.command. Earlier steps stay done.
";

pub const MCP_HELP: &str = "\
Usage: notecraft mcp --automation-read-root DIR --automation-write-root DIR [--workspace DIR]

Serves the commands as Model Context Protocol tools (list_commands, execute, batch) on
stdin and stdout, until stdin closes. Both roots are required: the server reads only below
the read root and writes only below the write root. --workspace, below the read root, is
opened at start; without it an agent opens or creates one with workspace.open or
workspace.create.
";

fn describe(arg: &OsStr) -> String {
    format!("{:?}", safe_os(arg))
}

struct OptSpec {
    name: &'static str,
    takes_value: bool,
}

#[derive(Default)]
struct Collected {
    values: Vec<(&'static str, OsString)>,
    flags: Vec<&'static str>,
    positionals: Vec<OsString>,
}

impl Collected {
    fn value(&self, name: &str) -> Option<&OsString> {
        self.values.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.contains(&name)
    }

    fn text(&self, name: &str) -> Result<Option<String>, Usage> {
        match self.value(name) {
            None => Ok(None),
            Some(v) => match v.to_str() {
                Some(t) => Ok(Some(t.to_string())),
                None => Err(Usage::new(format!("{name} is not valid Unicode"))),
            },
        }
    }
}

enum Stop {
    Help,
    Usage(Usage),
}

fn starts_with_dash(arg: &OsStr) -> bool {
    arg.as_encoded_bytes().first() == Some(&b'-')
}

fn collect(args: &[OsString], specs: &[OptSpec]) -> Result<Collected, Stop> {
    let mut out = Collected::default();
    let mut i = 0;
    while i < args.len() {
        let Some(arg) = args.get(i) else { break };
        i += 1;
        if arg == "--help" || arg == "-h" {
            return Err(Stop::Help);
        }
        let text = arg.to_str();
        let is_long = text.is_some_and(|t| t.starts_with("--") && t.len() > 2);
        if !is_long {
            if starts_with_dash(arg) && arg != "-" {
                return Err(Stop::Usage(Usage::new(format!("unknown option {}", describe(arg)))));
            }
            out.positionals.push(arg.clone());
            continue;
        }
        let t = text.unwrap_or_default();
        let (name, inline) = match t.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (t, None),
        };
        let Some(spec) = specs.iter().find(|s| s.name == name) else {
            return Err(Stop::Usage(Usage::new(format!("unknown option {}", describe(OsStr::new(name))))));
        };
        let taken = out.values.iter().any(|(n, _)| *n == spec.name) || out.flags.contains(&spec.name);
        if taken {
            return Err(Stop::Usage(Usage::new(format!("{} is given more than once", spec.name))));
        }
        if !spec.takes_value {
            if inline.is_some() {
                return Err(Stop::Usage(Usage::new(format!("{} takes no value", spec.name))));
            }
            out.flags.push(spec.name);
            continue;
        }
        let value = match inline {
            Some(v) => OsString::from(v),
            None => {
                let Some(next) = args.get(i) else {
                    return Err(Stop::Usage(Usage::new(format!("{} needs a value", spec.name))));
                };
                i += 1;
                next.clone()
            }
        };
        if value.is_empty() {
            return Err(Stop::Usage(Usage::new(format!("{} needs a value", spec.name))));
        }
        out.values.push((spec.name, value));
    }
    Ok(out)
}

/// What the grammar says about `args`: a parsed invocation, or the reason it is not accepted.
pub fn parse(args: &[OsString]) -> Result<Parsed, Usage> {
    // With no argument, `notecraft` opens the desktop window (commands.md §9.1), as `app` does.
    let Some(first) = args.first() else { return Ok(Parsed::App) };
    let rest = args.get(1..).unwrap_or_default();
    match first.to_str() {
        Some("--version" | "-V") => {
            if rest.is_empty() {
                Ok(Parsed::Version)
            } else {
                Err(Usage::new("--version takes no other argument"))
            }
        }
        Some("--help" | "-h") => Ok(Parsed::Help(Topic::Main)),
        Some("mcp") => parse_mcp(rest),
        Some("app") => parse_app(rest),
        Some(t) if t == "--control" || t.starts_with("--control=") => parse_control(args),
        Some("commands") => parse_commands(rest),
        Some("run") => parse_run(rest),
        _ => Err(Usage::new(format!("unknown subcommand {}", describe(first)))),
    }
}

/// `--control PORT [--automation-write-root DIR]`: the window with the control channel (ADR 0013 #8).
fn parse_control(args: &[OsString]) -> Result<Parsed, Usage> {
    let specs = [OptSpec { name: "--control", takes_value: true }, OptSpec { name: "--automation-write-root", takes_value: true }];
    let c = match collect(args, &specs) {
        Ok(c) => c,
        Err(Stop::Help) => return Ok(Parsed::Help(Topic::App)),
        Err(Stop::Usage(u)) => return Err(u),
    };
    if let Some(extra) = c.positionals.first() {
        return Err(Usage::new(format!("unexpected argument {}", describe(extra))));
    }
    let port = c.text("--control")?.and_then(|t| t.parse::<u16>().ok()).filter(|p| *p != 0);
    let Some(port) = port else { return Err(Usage::new("--control needs a port from 1 to 65535")) };
    Ok(Parsed::Control(ControlArgs { port, write_root: c.value("--automation-write-root").map(PathBuf::from) }))
}

fn parse_app(args: &[OsString]) -> Result<Parsed, Usage> {
    match args {
        [] => Ok(Parsed::App),
        [one] if matches!(one.to_str(), Some("--help" | "-h")) => Ok(Parsed::Help(Topic::App)),
        [first, ..] => Err(Usage::new(format!("app takes no argument, got {}", describe(first)))),
    }
}

fn parse_mcp(args: &[OsString]) -> Result<Parsed, Usage> {
    let specs = [
        OptSpec { name: "--automation-read-root", takes_value: true },
        OptSpec { name: "--automation-write-root", takes_value: true },
        OptSpec { name: "--workspace", takes_value: true },
    ];
    let c = match collect(args, &specs) {
        Ok(c) => c,
        Err(Stop::Help) => return Ok(Parsed::Help(Topic::Mcp)),
        Err(Stop::Usage(u)) => return Err(u),
    };
    if let Some(extra) = c.positionals.first() {
        return Err(Usage::new(format!("unexpected argument {}", describe(extra))));
    }
    let (Some(read_root), Some(write_root)) = (c.value("--automation-read-root"), c.value("--automation-write-root")) else {
        return Err(Usage::new("mcp needs both --automation-read-root DIR and --automation-write-root DIR"));
    };
    Ok(Parsed::Mcp(McpArgs { read_root: PathBuf::from(read_root), write_root: PathBuf::from(write_root), workspace: c.text("--workspace")? }))
}

fn parse_commands(args: &[OsString]) -> Result<Parsed, Usage> {
    let specs = [OptSpec { name: "--json", takes_value: false }, OptSpec { name: "--query", takes_value: true }];
    let c = match collect(args, &specs) {
        Ok(c) => c,
        Err(Stop::Help) => return Ok(Parsed::Help(Topic::Commands)),
        Err(Stop::Usage(u)) => return Err(u),
    };
    if let Some(extra) = c.positionals.first() {
        return Err(Usage::new(format!("unexpected argument {}", describe(extra))));
    }
    Ok(Parsed::Commands { json: c.flag("--json"), query: c.text("--query")? })
}

fn parse_run(args: &[OsString]) -> Result<Parsed, Usage> {
    let specs = [
        OptSpec { name: "--params", takes_value: true },
        OptSpec { name: "--params-file", takes_value: true },
        OptSpec { name: "--workspace", takes_value: true },
        OptSpec { name: "--automation-read-root", takes_value: true },
        OptSpec { name: "--automation-write-root", takes_value: true },
        OptSpec { name: "--script", takes_value: true },
    ];
    let c = match collect(args, &specs) {
        Ok(c) => c,
        Err(Stop::Help) => return Ok(Parsed::Help(Topic::Run)),
        Err(Stop::Usage(u)) => return Err(u),
    };
    if let Some(script) = c.value("--script") {
        if !c.positionals.is_empty() || c.value("--params").is_some() || c.value("--params-file").is_some() {
            return Err(Usage::new("--script cannot be combined with a command id, --params or --params-file"));
        }
        let Some(workspace) = c.text("--workspace")? else { return Err(Usage::new("run needs --workspace DIR")) };
        return Ok(Parsed::Script(ScriptArgs {
            script: PathBuf::from(script),
            workspace,
            read_root: c.value("--automation-read-root").map(PathBuf::from),
            write_root: c.value("--automation-write-root").map(PathBuf::from),
        }));
    }
    if let Some(extra) = c.positionals.get(1) {
        return Err(Usage::new(format!("unexpected argument {}", describe(extra))));
    }
    let Some(id) = c.positionals.first() else { return Err(Usage::new("run needs a command id")) };
    let Some(id) = id.to_str() else { return Err(Usage::new("the command id is not valid Unicode")) };
    if c.value("--params").is_some() && c.value("--params-file").is_some() {
        return Err(Usage::new("--params and --params-file cannot be used together"));
    }
    let Some(workspace) = c.text("--workspace")? else { return Err(Usage::new("run needs --workspace DIR")) };
    let params = match (c.text("--params")?, c.value("--params-file")) {
        (Some(text), _) => ParamsSource::Inline(text),
        (None, Some(file)) => ParamsSource::File(PathBuf::from(file)),
        (None, None) => ParamsSource::None,
    };
    Ok(Parsed::Run(RunArgs {
        id: id.to_string(),
        params,
        workspace,
        read_root: c.value("--automation-read-root").map(PathBuf::from),
        write_root: c.value("--automation-write-root").map(PathBuf::from),
    }))
}

/// The usage-error text for stderr: the message, then the hint.
pub fn render_usage(usage: &Usage) -> String {
    format!("notecraft: error: {}\nTry 'notecraft --help' for usage.\n", safe_text(&usage.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn app_opens_the_window_with_no_argument_or_when_named_and_takes_no_argument() {
        assert_eq!(parse(&os(&["app"])), Ok(Parsed::App));
        assert_eq!(parse(&os(&[])), parse(&os(&["app"])), "no argument opens the window, like `app`");
        assert_eq!(parse(&os(&["app", "--help"])), Ok(Parsed::Help(Topic::App)));
        assert!(parse(&os(&["app", "x"])).is_err());
    }

    #[test]
    fn control_takes_a_port_and_an_optional_write_root() {
        assert_eq!(parse(&os(&["--control", "7777"])), Ok(Parsed::Control(ControlArgs { port: 7777, write_root: None })));
        let p = parse(&os(&["--control=7777", "--automation-write-root", "/w"]));
        assert_eq!(p, Ok(Parsed::Control(ControlArgs { port: 7777, write_root: Some(PathBuf::from("/w")) })));
        for args in [&["--control"][..], &["--control", "0"], &["--control", "70000"], &["--control", "x"], &["--control", "1", "extra"]] {
            assert!(parse(&os(args)).is_err(), "{args:?}");
        }
    }

    #[test]
    fn values_may_look_like_options_and_equals_form_works() {
        let p = parse(&os(&["run", "a.b", "--params", "--help", "--workspace=/w"])).unwrap();
        let Parsed::Run(r) = p else { panic!("not run") };
        assert_eq!(r.params, ParamsSource::Inline("--help".into()));
        assert_eq!(r.workspace, "/w");
    }

    #[test]
    fn repeated_empty_missing_and_extra_are_usage_errors() {
        for args in [
            &["run", "a.b", "--workspace", "w", "--workspace", "w"][..],
            &["run", "a.b", "--workspace="],
            &["run", "a.b", "--workspace"],
            &["run", "a.b", "c.d", "--workspace", "w"],
            &["run", "a.b"],
            &["commands", "x"],
            &["run", "a.b", "--workspace", "w", "--Params", "{}"],
        ] {
            assert!(parse(&os(args)).is_err(), "{args:?}");
        }
    }
}
