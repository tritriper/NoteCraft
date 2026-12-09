# ADR 0009 — The `notecraft` command line: a library entry point, std argument parsing, three exit codes and confinement to the workspace

- **Status:** accepted (US-L0-05)
- **Date:** 2026-11-29 · **Amended:** 2026-12-01 (spec gate-1.6, D-47, see the last section)
- **Story:** US-L0-05, minimal CLI (F-AG-01; UC-18; EF-12), with the US-L0-11 carry-over (the
  "waits" route of AT-L0-11-a across two CLI processes)
- **Builds on:** ADR 0003 (registry, errors), ADR 0005 #8 and #12 (roots, `--workspace` names the
  project folder), ADR 0007 and 0008 (lock wait, `Session::set_process`, open outcomes)

## Context

commands.md §9.1 fixes the CLI surface: `notecraft commands [--json] [--query TEXT]`,
`notecraft run <id> [--params JSON | --params-file FILE] --workspace DIR`, `run --script FILE`,
`mcp`, `--control PORT`, `--version`; exit codes `0` success, `1` a command failed (error JSON on
stderr), `2` usage error (unknown command, malformed params JSON, missing flags); and `run` is
confined to the project folder given by `--workspace` unless `--automation-read-root` /
`--automation-write-root` say otherwise. US-L0-05 adds: stdout is the JSON result (AT-a), an
unknown command gives exit 2 and a readable message (AT-b), a failing command exit 1 and the error
object on stderr (AT-c), `commands --json` lists every command with its params schema (AT-d), and
`workspace.create` outside the write root gives `outside_roots`, exit 1, nothing written (AT-e).

What the spec leaves open, and what the code base imposes:

- AT-L0-05-a names `page.create`, an L1 command. In L0 the only registered commands are
  `workspace.*` and `edit.undo`/`edit.redo`. Each CLI run is its own session, so `edit.undo`
  always has nothing to undo, and **no built-in command takes the write lock and succeeds**. The
  US-L0-11 carry-over (two CLI processes that write the same workspace wait for each other) can
  therefore not be shown with the shipped registry; test commands must not reach the shipped
  binary (ADR 0003 #9).
- `run` "opens the workspace, runs one command": that cannot hold for `workspace.create` (there is
  nothing to open yet) and is redundant for `workspace.open`.
- `ui.*` commands are "not available headless (CLI/MCP report `disabled`)" (commands.md §8), but
  they live in `ui-egui`, which the CLI does not link, so the engine's registry does not know them.
- The other Craft CLIs (conventions only): WordCraft's and GridCraft's parse argv with std and
  write English messages prefixed with the binary's name; PhotoCraft's uses clap. None translates
  its CLI text. craft-libs (rev `110d4a7`) has no argument parser: `craft-automation::args` checks
  the control-channel values and says that parsing the command line stays in the app.
- Windows: arguments are WTF-16 and may not be valid Unicode; `canonicalize` returns `\\?\`
  paths; a script that reads a native program's output in an older shell decodes it with the
  console code page, so non-ASCII UTF-8 bytes arrive garbled.

## Decisions

| # | Decision | Reason |
|---|---|---|
| 1 | **The CLI is a library with a thin binary.** `crates/cli/src/lib.rs` exposes `run(config: Config, args: &[OsString], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8` (the exit code) and `Config { registry: Registry, lock_wait: Duration }` with `Config::builtin()` (= `Registry::builtin()`, `LOCK_WAIT`). `src/main.rs` installs a silent panic hook, calls `run(Config::builtin(), …)` on the real streams and returns `ExitCode::from(code)`. `run` catches an escaped panic itself and turns it into exit 1 with the error object `{code: "io", details.reason: "internal"}`, so no input ever gives Rust's exit code 101. | Integration tests run the built binary for everything the shipped registry can do. The waits route and the "a command writes a file" route need test commands: the test binary re-executes itself as a child that calls `run` with a registry that adds fixtures, which is the same code path as the binary except the registry. No test command, feature flag or environment switch can reach the shipped binary (ADR 0003 #9). The lock wait is a field of `Config`, not a flag, so tests can shorten it without adding a user-visible option. |
| 2 | **Argument parsing uses std only** (no clap, no new dependency). Grammar: the first argument is a subcommand (`commands`, `run`, `mcp`) or `--version`/`-V`/`--help`/`-h`; options follow their subcommand, in any order, as `--name VALUE` (the next argument is the value, verbatim, even when it starts with `-`) or `--name=VALUE`. An unknown option, a repeated option, a missing or empty value, an extra positional argument, `--params` together with `--params-file`, and a missing `--workspace` for `run` are usage errors (exit 2). `--help`/`-h` as a standalone argument after a subcommand prints that subcommand's help on stdout, exit 0. The command id, `--params`, `--query` and `--workspace` must be valid Unicode (else exit 2, naming the option); `--params-file` and the two root options accept any OS path. | Suite precedent (WordCraft, GridCraft); craft-libs has no parser to reuse (rule 9). The grammar is small and fixed by commands.md; std keeps the exact exit code 2 and the wording under our control and handles non-Unicode arguments without a lossy conversion. A repeated confinement option is refused rather than "last one wins". `--workspace` becomes the `path` parameter of `workspace.open`, a JSON string, so it must be Unicode. |
| 3 | **Streams and exit codes.** Exit 0: stdout is exactly one JSON value (the command's result, or the command list) followed by one newline; stderr may hold warning lines (#6). Exit 1: stdout is empty; stderr is exactly one line, the error object `{code, message, details}` as JSON. Exit 2: stdout is empty; stderr holds readable text, `notecraft: error: …` then a hint line naming `notecraft --help`. A closed stdout (`BrokenPipe`) ends the run quietly with the exit code the command earned; another stdout failure is exit 1 with an `io` error object (`details.reason: "stdout"`). | commands.md §9.1, AT-b, AT-c. A script can tell the three outcomes apart by the code alone and parse stderr as JSON exactly when the code is 1. The broken-pipe rule is the suite's (`… --json \| head`). |
| 4 | **Order of `run`, nothing touched before the command is known and valid.** (a) Parse the arguments (exit 2). (b) Read and parse the params (exit 2 when not JSON; absent params are `{}`). (c) Look the id up in the registry; if absent, run it on a session with no workspace, which returns `unknown_command` (exit 2, readable message) or, for a `ui.*` id, `disabled` (#9, exit 1). (d) `spec.params.validate` (exit 1, `invalid_params`). (e) Resolve the roots (#5). (f) Build the session: `set_roots`, `set_process(Process::Cli)`, `set_lock_wait(config.lock_wait)`. (g) Unless the command's handler is `Lifecycle::Create` or `Lifecycle::Open`, run `workspace.open` with `{path: --workspace}` (exit 1 with its error). (h) Run the command (exit 0 or 1). Params that are valid JSON but not an object are `invalid_params` from the schema (exit 1), not a usage error. | An unknown or invalid command never opens the workspace, so it never recovers, sweeps or clears a stale lock as a side effect. `workspace.create` has nothing to open; `workspace.open` is the open, and its result (`recovery`, `staleLock`) is then the printed result. Validating once more in `Session::run` is harmless. |
| 5 | **Confinement.** The read root is `--automation-read-root` when given, else the `--workspace` folder; the write root is `--automation-write-root` when given, else the `--workspace` folder; both go to `Roots::new` (canonical). `--workspace` is required for every `run`, including `workspace.create` and `workspace.open`, where it is only the default root. The default root is the folder as given: when `--workspace` names the `notecraft/` folder, the run is confined to that folder (so `workspace.create` there is `outside_roots`, and the staging sweep in the project folder is skipped). A root option naming a missing folder, a file or an unresolvable path is a usage error (exit 2). When a root defaults to `--workspace` and that folder does not exist, the run stops with `not_found` (`details.path`), exit 1, the code `workspace.open` gives for a missing project folder. | commands.md §9.1 and §1 Confinement; AT-e. Defaulting each root separately makes AT-e's "only `--automation-write-root W`" case well defined (reads stay in the workspace). Confining to the smaller folder never widens what a run may touch. Root options are configuration, so a bad one is a usage error; the workspace folder is the command's subject, so its absence is a command failure. |
| 6 | **The implicit open is a read-write open, as the app's**, with the default lock wait (5 s) for the command that follows. Its outcome is not printed on stdout. When it reports `readOnlyReason`, `recovery`, `staleLock: true` or a `notice`, the CLI writes one `notecraft: warning: …` line per item to stderr, and only when the command then succeeds (exit 0); a failing command's stderr stays the single error object. A read-only open (`newerFormat`, `noLock`, `recovery`) makes every mutating command fail with `read_only` and its `details.reason` (exit 1). A busy lock at open opens read-write without recovery (ADR 0008 #10) and the command waits for the lock; after 5 s it fails with `disabled`, `reason: "locked"`, `details.holder` (exit 1). | ADR 0007 #1 and ADR 0008 #10 make "waits" the CLI's route for AT-L0-11-a. Opening read-only for read commands would make `workspace.info` report `readOnly: true` (`requested`), which is false. Rule 15: a half-recovered or read-only workspace is said, without breaking "stdout is exactly the result". |
| 7 | **JSON output is ASCII.** Results, the command list and error objects are serialised compactly with every non-ASCII character escaped as `\uXXXX` (surrogate pairs above U+FFFF), through a `serde_json` formatter. The value is unchanged; only its bytes differ. | The same bytes on every platform and shell: no console code page can garble a name or a path, and U+2028/U+2029 or bidi controls cannot reach a terminal raw. `serde_json` is already a workspace dependency; no new crate. |
| 8 | **Readable text is English, escaped and clipped.** Help, usage errors and warnings are English, written as UTF-8 through std (std writes to a Windows console in UTF-16). Text that comes from the user or from disk (an id, a path, an option value, a `notice`) has control characters (C0, DEL, C1) and bidi controls escaped and is clipped to 200 characters on a character boundary. Error objects keep the engine's English `message`; the `code` is the contract. Routing the readable text through craft-i18n: see the amendment (D-47). | Escaping keeps a hostile argument from forging or hiding a line. |
| 9 | **`ui.*` ids are `disabled` headless, in the engine.** `Session::run` with an id that is not registered and whose area is `ui` returns `disabled` with `details.reason: "headless"`, instead of `unknown_command`. In the app, `ui-egui` registers its `ui.*` commands, so they are found first. | commands.md §8. Putting the rule in the engine gives the CLI and MCP (US-L0-06) the same error (EF-12) without a list of UI ids below `ui-egui`. Reversible: a mistyped `ui.` id is also "disabled", which the spec room may prefer to be `unknown_command` once the engine knows the UI ids. |
| 10 | **Params input.** `--params JSON` or `--params-file FILE`, at most 64 MiB either way (16 MiB until US-L1-01: commands.md §1.0 sets the entry point's cap at 64 MiB) (read through a bounded reader, so a FIFO or `/dev/zero` cannot exhaust memory; a FIFO without a writer blocks, as a shell redirect would); a leading UTF-8 BOM in the file is dropped; anything that is not UTF-8 JSON is exit 2 with `serde_json`'s position message (never the content). The params file is read by the CLI for its caller and is not confined to the roots: its content only ever becomes the parameters, and no error echoes it. | commands.md §9.1, "malformed params JSON → exit 2". `--params-file /dev/stdin` keeps piping possible. The 64 MiB bound is above any command's limits (strings ≤ 1 MiB, page Markdown 10 MiB) and far below what would hurt. |
| 11 | **Parts of the surface that are not built yet say so** (rule 15). `run --script FILE` (done in US-L1-01, ADR 0014 #10: its pre-check refuses a `workspace.create`, `workspace.open` or `workspace.close` step, exit 2, because the workspace is `--workspace`), `mcp` (US-L0-06), `--control PORT` (US-L0-09) and `notecraft` with no argument (the desktop app, US-L0-07; since 2026-12-07 it opens the window, ADR 0013 #1) exit 2 with a message that the feature is not available yet. `mcp` keeps refusing to start without both roots once it exists (rule 18). | Never present a missing feature as success. `--script` is deferred: commands.md gives its input and its stop rule but not what stdout holds for several results, nor its exit code; it is not in AT-L0-05-a..e. |

## Consequences

- `crates/cli` gains `src/lib.rs` (library `notecraft_cli`) beside `src/main.rs`; both crate roots
  deny the never-crash lints (`cargo xtask lints`). It depends on `notecraft-engine` and
  `serde_json`; `notecraft-mcp` stays declared for US-L0-06. No new external crate, no
  `Cargo.lock` change beyond the edge to `serde_json`. The CLI stays out of `cargo xtask wasm`.
- `engine` gains only the `ui.*` rule (#9). The lock wait, `set_process` and `Roots` are used as
  they are.
- `notecraft run edit.undo` and `edit.redo` always fail with `disabled` (`nothing_to_undo`): one
  run is one session and the history is per session (SPEC §4.2). Undo from scripts needs a
  long-lived session (MCP `execute`, or the control channel).
- Until L1, no shipped command takes the write lock and succeeds: the waits route and the
  file-writing route are tested through `run` with fixture commands in child processes. US-L1-01
  re-runs AT-L0-05-a with `page.create` and AT-L0-11-a with two `notecraft run page.create`
  processes on the built binary.
- Result paths on Windows are the engine's canonical `\\?\` form (ADR 0005 #12); tests compare
  canonical paths, never strings. Tests build `--params` with `serde_json`, never by formatting,
  so Windows backslashes stay valid JSON.
- US-L0-06 reuses #5's root rules (both roots mandatory there), #9 and the error objects; US-L0-13
  compares `commands --json` with `list_commands`.
- Each crate's hostile sweep (US-L0-08) gets the CLI's argument list (TASKS.md of US-L0-05).

## Amendment 2026-12-01 (spec gate-1.6, D-47)

- **The rule-16 departure of #8 is withdrawn.** Spec gate-1.6 requires the readable CLI text (help,
  usage errors, the readable stderr line) to go through craft-libs `craft-i18n` with English keys;
  JSON results and error objects stay a machine contract and are never translated. The strings are
  English and already isolated in `args.rs` and `exec.rs`, so wiring changes no wording. Wiring is
  **not done yet**: it is recorded in `docs/gaps.md` (M0, item 1) as a gap with its reason, not as a
  permanent departure.
- **`--workspace` is required for every `run`**, `workspace.create` and `workspace.open` included
  (absent: exit 2). For those two, `params.path` defaults to `--workspace` (filled in before the
  params are validated). When both are given they must name the same workspace: equal text, equal
  canonical paths, or one is the other's `notecraft/` folder (a project folder and its workspace
  folder name one workspace, commands.md `workspace.open`); otherwise exit 2, nothing touched. The
  check runs after schema validation, so a malformed `path` stays `invalid_params` (exit 1). This
  replaces the former
  `outside_roots` for a `params.path` outside `--workspace` (#5, AT-e keeps `outside_roots` for
  `--automation-write-root`).
- **`run --script FILE` moved to L1** (AT-L1-01-g, commands.md section 9.1.1); #11 answered it
  with exit 2 and "not available yet" until US-L1-01 (done; its pre-check refuses
  `workspace.create|open|close` steps with exit 2, ADR 0014 #10).

## Amendment 2026-12-07 (US-L1-11, G2-55): notices

- `workspace.open` may carry `notices: [{code, message, path}]` (absent when there is none). Today's only
  code is `front_matter_unreadable` with the message "The metadata of this page could not be read" and the
  workspace-relative `path` of the page (at most 200 per open). The implicit open of `run` and
  `run --script` writes one `notecraft: warning: <message> (<path>)` line per notice to stderr, after the
  items of #6 and only when the command succeeds; the text is escaped and clipped like every readable line (#8).

## Amendment 2026-12-09 (US-L0-10 retouch, AT-L0-10-d): the actor

- Every command a CLI run executes (`run`, `run --script`, the implicit `workspace.open`) is called as the actor `{kind: "cli", name}`. `name` is the value of the environment variable `NOTECRAFT_ACTOR` when it is set and not empty; the engine strips control characters and keeps at most 256 bytes (ADR 0017 #3). The variable names a caller for the journal and the undo step; it never changes what a command does and is never written into an item file.
