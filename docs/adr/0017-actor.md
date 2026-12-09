# ADR 0017 — The actor of a call

- **Status:** accepted (US-L0-10 retouch, AT-L0-10-d)
- **Date:** 2026-12-09
- **Story:** US-L0-10 (transactions), SPEC 5.0.2 (Actor), file-format (journal), AT-L0-10-d
- **Builds on:** ADR 0003 (commands and undo), ADR 0006 and 0008 (journal), ADR 0009 (CLI), ADR 0010 (MCP)

## Context

SPEC 5.0.2: every call to `Session::run` carries who made it, outside the params. The actor is kept in the
undo step and the transaction journal, and later in the change feed (SPEC 5.0.7, AT-L1-13-f); it is never
written into an item file, because like a last-edited field it would make concurrent edits conflict.

## Decisions

| # | Decision | Reason |
|---|---|---|
| 1 | `Actor {kind, name?}` lives in `notecraft-store` (the journal codec needs it) and is re-exported by `notecraft-engine`. `kind` is `app`, `cli`, `mcp` or `control`. JSON: `{"kind": "cli", "name": "bot"}`; `name` is left out when there is none. | One type for the journal, the step and the later feed. |
| 2 | `Session::run(id, params, &Actor)` and `Session::batch(commands, &Actor)`. A batch has one actor for all its commands. | SPEC 5.0.2; D-49. |
| 3 | **The name is cleaned, not refused:** control characters (Unicode `Cc`) are removed, the rest is cut at 256 bytes on a character boundary, and a name with nothing left is no name. | A name comes from an environment variable or a client; refusing a call because of a label would make the label a way to lock an agent out. The journal codec bounds `command` at 256 bytes the same way. |
| 4 | **Journal:** a journal gains an optional `actor` key (after `command`). Replay never reads it; a journal without it still replays. A damaged `actor` (wrong shape, unknown kind) reads as none, so a good journal is never made unreadable by a label (recovery must still run). The compensation journal of a failed commit carries the actor of the command. Single-file commits write no journal (ADR 0008); their actor is in the undo step only. | file-format journal paragraph; AT-L0-10-d. |
| 5 | **Undo step:** each step keeps the actor that made it; undo and redo by someone else do not change it. `Session::history()` returns `HistoryEntry {command, actor}` for the undo steps, oldest first, read-only. No user-visible command was added (commands.md has none). The commit of an undo or redo records the actor that asked for it in its journal. | A later history panel and the feed read it from here. |
| 6 | A handler may read `Ctx::actor()`. Nothing in the repository writes it into an item file; the CLI and MCP tests grep the tree after real writes. | SPEC 5.0.2 (never written into item files). |
| 7 | **Call sites:** the app window (`ControlHost::execute`) is `app`; a request from the control channel is `control`; every CLI run (`run`, `run --script`, the implicit open) is `cli` with `name` from `NOTECRAFT_ACTOR` when set and not empty (ADR 0009); every MCP call is `mcp` with the client name (ADR 0010). | A1. |
| 8 | **Change feed (AT-L1-13-f) is not built.** The actor sits in the step and the journal and is reachable through `Ctx::actor()` and `Session::history()`, where the feed can take it. | Scope. |

## Open

- The MCP revision 2026-07-28 sends the client info with each request; the exact field is not in the spec copy.
  The server reads `params.clientInfo.name` and `params._meta.clientInfo.name` of a request and falls back to
  `initialize`'s `params.clientInfo.name` (ADR 0010 amendment). Revisit when craft-libs `mcp-server` passes it on.
