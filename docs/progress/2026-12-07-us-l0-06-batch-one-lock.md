# 2026-12-07 — US-L0-06: MCP `batch` holds one lock, one journal (spec D-49)

- `Session::batch` takes the workspace write lock once, runs the handlers without writing (later commands read what
  earlier ones staged), commits everything as one transaction and records one undo step. A failure at command k
  writes nothing, pushes no step and leaves the session as it was; the error keeps the failing command's object and
  gains `details.failedIndex` (0-based; `details.index` and `details.command` are kept).
- Removed: the per-command lock, the write-then-take-back, and the `rolledBack` / `rollbackError` details.
- Tests: `crates/engine/tests/it/batch_lock.rs`, and a failed-batch test in `crates/cli/tests/it/mcp.rs`.
- Decisions: [ADR 0010](../adr/0010-mcp-server.md) #3 and #4 amended.
