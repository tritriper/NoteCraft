# ADR 0015 — Lossless Markdown round trip: raw blocks, a bounded front matter reader, adopted pages in memory

- **Status:** accepted (US-L1-11); the front matter reader is **provisional** until craft-libs has one (rule 9, G2-47)
- **Date:** 2026-12-07
- **Story:** US-L1-11, lossless Markdown round trip (UC-12, UC-19; F-GT-02; ENF-02)
- **Builds on:** ADR 0004 #11 (derived ids), ADR 0009 (CLI warnings), ADR 0011 (Markdown parser), ADR 0014 (pages on disk). Lead-tech rows: spec gate-2 G2-45, G2-47, G2-48, G2-55.

## Context

file-format §1 and §8 say unchanged blocks keep their source text and a page whose model did not change is
not written; §2.1 says a Markdown file NoteCraft did not create is a page with a derived id, written into a
new front matter only at its first write. ADR 0014 #2 left such files out ("not a page"); this story brings
them in and widens the front matter subset.

## Decisions

| # | Decision | Reason |
|---|---|---|
| 1 | **Every part of a file that NoteCraft does not map is a raw block.** `md::Document` lists the top-level blocks the parser finds, and now also every non-blank stretch between them (link reference definitions) as `BlockKind::Other`; footnote definitions, `$$` display math (a paragraph that starts with `$$`) and setext headings are `Other`; other HTML is `Html` (`Toggle` for `<details>`). The accepted variants of file-format §4.5 (`*`, `+`, `1)` lists, odd spacing) stay mapped (`List`) and are written back untouched. A byte order mark is skipped before parsing (it hid a front matter) and kept in the text. `write()` still re-emits the source and replaces only edited blocks, so CRLF, trailing spaces and a missing final newline survive. | AT-L1-11-a, -c. The raw block is the fallback of §4.5 ("Raw: any other Markdown or HTML, verbatim, never altered"). |
| 2 | **The front matter reader is a bounded YAML subset in `md::frontmatter`** (`read_entries`): top-level keys in file order; values are a scalar (plain, single- or double-quoted), a flow list `[a, "b"]` or a block list (`- a` lines) of scalars. Anything else (maps, nested lists, block scalars, anchors, multi-line values, lists over `MAX_LIST` = 1,000 items, a quote that does not close) is `Value::Raw`: the lines are kept verbatim and give no value, never an error. Limits: the block is at most `MAX_BYTES` (64 KiB), at most `MAX_KEYS` (1,000) keys (`TooLarge`), flow nesting is refused rather than followed (no recursion). `fence_state` tells absent, closed, unclosed and too large apart. Writing stays line-level (`set_key`, ADR 0014 #1): no key is ever re-serialised. Hostile inputs are in `md`'s sweep (`tests/it/reader.rs`). **Provisional:** a shared reader belongs in craft-libs (rule 9); when it exists this module's reader moves there in its own PR. | G2-47. Unknown keys must survive and the system keys must read leniently; a full YAML parser is neither bounded nor needed. |
| 3 | **An adopted page is a `.md` file under `pages/` without an `id` of its own.** Its id is the derived UUIDv8 of file-format §2.1 (`engine::adopted_id`: SHA-256 of the workspace id as written in `workspace.json` (new `store::Manifest::id_text`), `/`, and the path relative to `pages/` in NFC; the first 122 bits fill the free bits of RFC 9562 §5.8 in order: 48, version `8`, 12, variant `10`, 62). Its title is the file stem as written (**provisional**, G2-48). It is in memory only: a scan, `workspace.open` and `workspace.close` write nothing (AT-L1-11-b, -d). It sits in the tree where its folder is: `pages/x.md` is a root page, `pages/p/x.md` is a child of the page `p.md`. It reserves no short id (its name has none). `adopted_id` lives in the engine for now; ADR 0004 #11 puts `Id::derived` in `model`, and it moves there with US-L1-17 (not done here: `model` is outside this story). | file-format §2.1, ADR 0004 #11, AT-L1-11-d. The reading of "the first bits ... are the 122 free bits" as an in-order fill is mine; the spec room should confirm it before US-L1-17-b relies on two clones agreeing with another implementation. |
| 4 | **The first write by an existing command adds the front matter** (file-format §4.1, "added on first write"): `page.rename`, `page.trash` and `page.restore` on an adopted page write `id` (the derived one), `title` (the stem unless the file has one), `created` (now) and the command's own key, in canonical order, on top of the body bytes, which stay as they were. A file with a CRLF-only body gets CRLF front matter lines; a BOM stays first. A file that has a front matter but no usable `id` (including an `id:` that is not an id, which is replaced) keeps all its keys and gains only what it lacks. Nothing else writes an adopted file. | file-format §4.1, §8. |
| 5 | **Unreadable front matter** (an opening `---` with no closing fence, or the closing fence beyond 64 KiB) lists the page with its derived id and stem title, keeps the raw front matter, and never rewrites it: `page.rename`, `page.trash` and `page.restore` return `invalid_params` with `details.reason: "front_matter_unreadable"` (and `field`, `path`). YAML outside the subset is not unreadable. `workspace.open` reports each such page in `notices` (ADR 0009 amendment). | AT-L1-11 errors line; G2-55. |
| 6 | **Page-level behaviour that follows:** an adopted page is a normal page for every page command, so `page.delete` and `page.emptyTrash` remove an adopted file in a deleted subtree (the US-L1-01 review test that expected a `.md` without front matter to stay now expects it removed with its parent). An adopted page has no `order`: it sorts after keyed siblings, and `page.create` with `after` it is `unsupported` (`order_keys_unusable`, ADR 0014 #4) until an order exists. | A page is a page; ADR 0014 #5's "stays and is never read" described files that were not pages. |

## Consequences

- `store::Manifest` gains `id_text`; `md` gains `read_entries`, `fence_state`, `Entry`, `Value`, `FenceState`; `Document::parse` reports more `Other` blocks; `engine` gains `adopted_id`, the `Adopted` kind of a page, and `notices` on `workspace.open`; `cli` prints a warning line per notice. `engine` depends on `unicode-normalization` (already used by `model`; MIT OR Apache-2.0).
- ADR 0014 #2 and the "not a page" parts of #5 are superseded by decisions 3 to 6 here.
- Left for later: listing and rescan (US-L1-02), watcher and conflicts (US-L1-13), merge of two clones (US-L1-17), page-less folder nodes (US-L1-17), block commands (US-L1-03 and following). The scan runs on every page command and on open, as before ADR 0014 #7.

## Review follow-up (US-L1-11)

- A front matter with more than `MAX_KEYS` keys cannot be parsed within the limits (SPEC §5.1.11): `fence_state` reports it like an oversized block, so it is unreadable (row 5), not `read_only`/`oversized`. A list over `MAX_LIST` items stays a raw value and does not make the block unreadable.
- `workspace.open` adds a last notice `notices_truncated` (with `count`, the number dropped) when more than 200 notices exist, and a `scan_incomplete` notice when the scan limit stops the scan.
- `Document::replace_block` writes a replacement's line endings as CRLF inside a CRLF block.
