# ADR 0010: MCP server and batch

Status: accepted (US-L0-06)

| # | Decision | Why |
|---|---|---|
| 1 | The protocol is craft-libs `craft-mcp-server` (rev of the other craft-libs crates; only `serde_json` below it). `notecraft-mcp` implements its `Tools` trait: three generic tools. | Rule 9: no private JSON-RPC. Its limits (1 MiB line, 1000 per JSON-RPC batch, `-32600` / `-32700`) are the spec's. |
| 2 | `serve` takes the input and output as arguments; the CLI passes the real stdin and its `stdout` parameter. Roots are mandatory in the CLI grammar (exit 2, message names both flags) and `Roots` confines every command. | Rules 18; tests can run the same entry in a child process with extra commands. |
| 3 | `Session::batch(&[(id, params)])` checks every command first (exists, valid params, an editing command: not undo, redo or `workspace.*`), runs them in order with their steps held back, and on success records one merged step (one change per file: first `before`, last `after`). On a failure it writes the earlier changes back and returns the failure's error with `details.index`, `details.command` and, when something had run, `details.rolledBack`. | One undo step (commands.md §1) and all or nothing for an agent. Lifecycle commands replace the session and clear the history, so they cannot be part of a step. |
| 4 | Each command of a batch takes the write lock for itself; the lock is not held across the batch. If another writer changes a touched file between two commands the take-back reports `conflict` (`rolledBack: false`) instead of overwriting. | Holding the lock across commands needs a re-entrant lock in the engine; the hash check keeps the outcome safe meanwhile. Open point for the spec room. |
| 5 | A tool error is never a JSON-RPC error; an unknown tool or arguments that fail the schema are (`-32602`). | SPEC §10.2. |
