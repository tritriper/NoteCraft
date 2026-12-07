# 2026-12-07 — ADR 0004: derived ids for adopted files

Spec gate-2.0 (D-50) defines the id of a Markdown file NoteCraft did not create: a UUIDv8 from
SHA-256(workspace id + "/" + NFC path relative to `pages/`), used in memory and written only at the
file's first write. ADR 0004 gains decision 11 and notes the exception in decision 1. Code comes with
US-L1-17.
