# NoteCraft architecture

> **Last reviewed:** 2026-11-25 · **Last updated:** 2026-11-27 · **Change:** minor (crash safety: design, ADR 0006)

How NoteCraft is built. At this stage (lot L0) the engine has the session, undo and the
command registry, and the model has stable ids; the store has the workspace on disk. The behaviour spec is being written in a separate spec repository; once the lead tech
settles the architecture from it, this file becomes the committed, current summary (the longer
working notes stay in the gitignored `plan/architecture.md`). Rules for working in the code are
in [`AGENTS.md`](../AGENTS.md); decisions are in [`adr/`](adr/).

## Layers

`cargo xtask layers` checks that a crate depends only on crates of a strictly lower layer, and
that nothing but `ui-egui` uses egui, eframe, winit or rfd. The table lives in
[`xtask/src/layers.rs`](../xtask/src/layers.rs).

| Layer | Crate | Job (planned) | wasm check |
|---|---|---|---|
| L0 | — | reserved | — |
| L1 | [`model`](../crates/model/src) | Data model: workspace, page, block, database, property, view; stable ids | yes |
| L2 | [`md`](../crates/md/src) | Pages as Markdown with front matter, read and written so hand edits survive | yes |
| L2 | [`query`](../crates/query/src) | Database views: filter, sort, group; the formula subset | yes |
| L3 | [`store`](../crates/store/src) | The workspace on disk inside a `.craft` project: merge-friendly text as the source of truth, a rebuildable cache | yes |
| L3 | [`search`](../crates/search/src) | Full-text index | yes |
| L4 | [`engine`](../crates/engine/src) | `Session`, undo/redo, the command registry (`CommandSpec`), the parity catalog | yes |
| L5 | [`mcp`](../crates/mcp/src) | MCP server exposing the commands as tools | no |
| L6 | [`ui-egui`](../crates/ui-egui/src) | The egui front end (no egui dependency until US-L0-07) | no |
| app | [`cli`](../crates/cli/src) | The `notecraft` binary: run commands, list them, start the MCP server | no |
| tooling | [`xtask`](../xtask/src) | `cargo xtask ci` and its checks | — |

## Principles

1. **Everything is a command.** Each user-visible action is a `CommandSpec` with a stable id,
   label, shortcut, parameter schema and `run` function. The UI, shortcuts, the CLI, the
   control channel and MCP all call the same session by id, with the same parameters and errors.
2. **Text is the source of truth.** Pages and databases live as files that diff and merge in Git;
   anything binary (index, cache) is rebuilt from them.
3. **Never crash.** Inputs are hostile until validated; errors are values; no `unsafe`.

## Data flow

### A command ([ADR 0003](adr/0003-command-registry-and-undo.md))

`Session::run(id, params)`: look up the id in the registry (`unknown_command`), validate the
parameters against the command's `ParamsSchema` (`invalid_params`, `details.field`), check
`enabled` (`disabled`, `details.reason`), call the handler with a `Ctx` that only stages file
changes, then commit them in order through the `Files` port. A failed write restores the files
already written, in reverse; a panic is caught and returned as `io`. A commit that changed bytes
records one undo step (file snapshots) and clears redo. `edit.undo` / `edit.redo` write the
snapshots back after checking that no file changed outside (`conflict`).

### Ids ([ADR 0004](adr/0004-stable-ids.md))

Every item has one `Id` (`model`) for its whole life: a UUIDv7 written as 26 Crockford base32
characters in upper case. Lower case is accepted on read; other spellings (I/L/O aliases, hyphens, spaces) are refused; any 128-bit value is accepted on read. Ids never
derive from a title or a path, and nothing changes them. `IdGen` keeps ids from one session in
creation order, even within one millisecond or when the clock goes back. It reads the time
through the `Clock` port and randomness through the `Entropy` port, so it never panics on any
target, wasm included. The session owns the generator (US-L0-03).

### The workspace on disk ([ADR 0005](adr/0005-workspace-on-disk.md), US-L0-03)

A workspace is the folder `notecraft/` inside a project folder (`pages/` and `attachments/`; no
`databases/` folder). `workspace.open` takes the project folder or its `notecraft/` folder
(`Project::locate`), and results report the project folder. `workspace.info` counts pages, databases
and rows below `pages/`, leaving the trash out. `store::Project` is the one place
that maps a project to that folder, so only it changes when the `.craft` project format is
settled. The store reads `workspace.json` with bounds (a regular file, at most 4 MiB). A manifest
it cannot read is `corrupt`, and nothing is written. A manifest from a newer format opens the
workspace read-only, and every mutating command then returns `read_only`. `workspace.create`
builds the whole tree in a staging folder and renames it into place, so a failure leaves nothing
behind and no existing file is overwritten. Opening and closing write nothing. After opening, every
write goes through the session's commit path and undo: a `Files` adapter over the store keeps each
path inside the workspace and writes it atomically with craft-libs' `craft-atomic` (temporary file, flush, rename). The format tag and newer-file detection come from craft-libs' `craft-format`. The CLI and MCP
set automation roots; a path outside them is `outside_roots`. Crates below L5 cannot reach the
network: `cargo xtask layers` and `cargo xtask lints` check it.

### Crash safety ([ADR 0006](adr/0006-multi-file-commit-journal.md), US-L0-10)

Each file is replaced atomically, so one file is always old or new. A command that changes two or
more files is a transaction with an intent journal ([ADR 0008](adr/0008-transactions-and-lock-follow-gate-1-5.md),
spec §5.0.6), under the write lock. The engine reads every target and compares it with what the session last
read (`seen`): a file that changed since gives `conflict` and nothing is written. It then writes each new content to
a temporary file beside its target and flushes it, writes `.local/journal/<txid>.json` (the commit point), applies
the operations (rename a temporary over its target, or remove it) and removes the journal. A crash before the
journal leaves temporaries that the next open deletes: the workspace is as it was. A crash after it is **replayed
forward** on the next open or the next command: an operation whose target already holds the new bytes is skipped,
one whose target still holds the old bytes is applied, and a target that holds neither is left untouched and listed
in `recovery.failed`, which opens the workspace read-only with reason `recovery`. A failure after the commit point
in a live command is undone by a second, compensating journal. `.cache/` holds nothing a transaction needs and may
be deleted at any time. The sweep removes only temporaries that no journal names. A handle that may not write never
replays: it reports the targets it did not apply. Commands cannot write inside `.cache/` or `.local/`.

## One writer at a time

Every mutating command, undo and redo take a lock on `notecraft/.local/lock` for the length of one
command ([ADR 0007](adr/0007-workspace-write-lock.md), US-L0-11). It is an operating-system lock
taken through the standard library, so it is dropped when its process dies, however it dies. The app,
the CLI and the MCP server therefore serialise their writes, including the read inside a
read-change-write. A second writer waits a bounded time (`Session::set_lock_wait`, 5 s by default),
then the command fails with `disabled` and reason `locked`, naming the holder (`process`, `pid`, `host`,
`since`) from the advisory record `.local/lock.json`. A record found when the lock is taken means the last
holder died: `workspace.open` reports it as `staleLock: true`, and recovery and the sweep run only while the
lock is held. `workspace.open` tries the lock once and never waits: when another process holds it, the
workspace opens read-write without recovering, and the next command recovers under the lock. Reads never
lock. A released lock removes the record and keeps the empty lock file (`create` writes it; the first
writer makes `.local/` and the file in a fresh clone; nothing deletes them). Where the file system has no
locks, or `.local/lock` cannot be made, the workspace opens read-only with reason `noLock` and a write gives
`read_only`.

## Command line

`crates/cli` is a library (`notecraft_cli::run(Config, args, stdout, stderr) -> u8`) and a thin binary
(`notecraft`: a silent panic hook, `run(Config::builtin(), ...)`, the exit code). Tests re-run the library with
extra fixture commands; nothing test-only reaches the binary ([ADR 0009](adr/0009-cli-run-surface.md)).
`run` works in a fixed order: parse the arguments, read the params, look the command up, validate the
params, resolve the roots, build a session (`Process::Cli`, 5 s lock wait), open the workspace
(except for `workspace.create` and `workspace.open`), run the command. An unknown or invalid command
never opens the workspace. Roots default to `--workspace`, so a run is confined to its project folder
unless `--automation-read-root` or `--automation-write-root` say otherwise. Exit 0: stdout is one ASCII
JSON value, stderr only `notecraft: warning:` lines (read-only open, recovery, a cleared stale lock, a
notice). Exit 1: stderr is one error object. Exit 2: readable usage text.

## Testing and gates

`cargo xtask ci` runs `fmt`, `clippy -D warnings`, `test`, `assets`, `layers`, `lints` and `wasm`;
`cargo xtask fuzz [--seconds N] [--seed S]` mutates a corpus of hostile pages and the test sources against
every reader of files (a short pass of it is one of the tests, bounded by time);
CI runs it on Linux, macOS and Windows ([`.github/workflows/ci.yml`](../.github/workflows/ci.yml)).
