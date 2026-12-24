# Gaps

> **Last reviewed:** 2026-11-26 · **Last updated:** 2026-11-27 · **Change:** major (regrouped by the lots of the behaviour spec, draft 2)

Everything known to be missing, grouped by the milestone that delivers it
([roadmap.md](roadmap.md)). This is the work list: when a story lands, remove or shrink its entry
here in the same change. At the scaffold stage nearly everything is missing; entries get the
usual detail (missing, evidence, impact, estimate) once development starts.

Kinds: **F** feature · **U** UI/UX · **FF** file format · **A** agent interface · **P** performance ·
**S** stability · **Q** quality gates.

## M0 — Foundations (L0)

### 1. No engine, workspace or agent surfaces (F, A, FF)
- **Open (US-L0-05, spec gate-1.6, D-47): CLI text not yet through craft-i18n.** Help, usage errors and the
  readable stderr line are English literals. Wiring craft-libs `craft-i18n` (rev `110d4a7`) needs the ICU4X data
  tree (about 20 new transitive crates, plus `windows-registry` and `objc2-foundation` per target, each to be checked
  against standards/licences.md), the catalogs embedded from a `CRAFT_I18N_DIR` checkout, and a `Cargo.lock`
  and `cargo xtask wasm` review; none of that fits a rework of the CLI. Not a permanent departure: do it with the
  UI's translation setup (US-L0-07); JSON results and error objects stay untranslated.
- **Open (US-L0-07): window text not yet through craft-i18n.** The window's strings pass through one `tr()` function
  (English is the key and the text), so wiring `craft-i18n` later changes one place; the same ICU4X data and
  `CRAFT_I18N_DIR` cost as for the CLI applies. The window's "Open…" and "Create…" are honest placeholders: they
  report "not available yet" because no folder picker (`rfd`) is wired; use `notecraft run workspace.open`/`create`.
  Sizes and fonts still come from egui's defaults; only colours come from `craft-theme` tokens.
- **Done (US-L0-02):** session, undo/redo and the command registry ([ADR 0003](adr/0003-command-registry-and-undo.md)).
- **Done (US-L0-03):** create, open, close and describe a workspace on disk, with the manifest codec,
  confined file access, and the network rules in `cargo xtask layers` and `lints`
  ([ADR 0005](adr/0005-workspace-on-disk.md)). **Still open there:** `conflicts` in the `workspace.open`
  result (L1), a web file-system backend (US-L0-07 or later), cleaning of staging folders and
  `*.craft_tmp` files left by a crash (done in US-L0-10). Spec gate-1.2 is done (D-43); trash
  detection in the item count is a front-matter scan until the L1 index exists.
- **Done (US-L0-10):** atomic multi-file commits with a forward-replaying intent journal in
  `.local/journal/<txid>.json`, the hash check before applying (`conflict`), recovery on `workspace.open` and in a
  session (`recovery: {replayed, rolledBack, failed}`, read-only `recovery`), a compensating transaction for a
  failure after the commit point, and the journal-aware sweep ([ADR 0008](adr/0008-transactions-and-lock-follow-gate-1-5.md),
  which supersedes [ADR 0006](adr/0006-multi-file-commit-journal.md) #1, #3 to #7, #10). **Still open there:** pruning of
  empty folders after a rollback (L1), the banner for `readOnlyReason: "recovery"`
  (US-L0-07), folder renames in the journal and streamed digests for files over 4 MiB (L1 attachments), the `seen`
  map as index revisions (L1), a staged-write API in craft-libs (the store composes `temp_name`, `sync_file`,
  `retry_rename`, `sync_dir`), a staged save keeps the permissions of the file it replaces (ADR 0008 #16) and refuses a link
  as target, and the spec-room points: the unit of `replayed` and `rolledBack` (operations and temporaries), `failed`
  for a read-only open that did not attempt a replay, replay continues after a failed operation, one-change commits
  keep no journal, `conflict` with `details.reason: "changed"`.
- **Done (US-L0-11):** one writer at a time: an OS lock per mutating command in `.local/lock`, a holder
  record, a bounded wait, `disabled`/`locked`, stale-lock detection on open, recovery and the sweep under
  the lock ([ADR 0007](adr/0007-workspace-write-lock.md)). **Still open there:** forwarding a command
  through the running app (US-L0-09), the UI wait and `staleLock`
  banner (US-L0-07), and the spec-room points (closed by gate-1.5: `staleLock` is a boolean, `disabled` carries `holder`, the lock is in `.local/`, no locks gives
  read-only `noLock`; still open: `host` is `null` in L0, one-try open when the lock is busy, `noLock` for every lock failure at open; see ADR 0008).
- **Done (US-L0-05):** `notecraft commands [--json] [--query]` and `notecraft run <id> --workspace DIR`
  with exit codes 0/1/2, ASCII JSON, confinement to the workspace folder
  ([ADR 0009](adr/0009-cli-run-surface.md)). **Still open there:** `mcp` (US-L0-06), the
  desktop app with no argument (US-L0-07 built it as `notecraft app`; no argument stays a usage error, ADR 0013). No shipped command writes a file yet, so AT-L0-05-a runs with
  `workspace.create`/`workspace.info` and a fixture command; US-L1-01 re-runs it with `page.create` on
  the built binary.
- **Done (US-L0-09):** `notecraft --control PORT` opens the window with the control channel on 127.0.0.1 (token file, `auth` first line, `engine.execute`, `engine.commands`, `ui.screenshot`, `ui.inspect`, command ids; [ADR 0013](adr/0013-desktop-window-and-offscreen-capture.md) #8 to #12). **Still open there:** `workspace.inspect`, `ui.click`, `ui.key` and `ui.text` answer `disabled` with `details.reason: "notImplemented"` until US-L1-29; `ui.screenshot` without `path` (the spec says `path?`; the command requires it); the control channel is not confined to automation roots (it runs the app's own session for the person who owns the token file); `workspace.open`/`create` from the channel does not update the window (empty state only).
- **Open (US-L0-06, spec gate-1.8): MCP protocol revision (A).** SPEC §10.1 announces revision `2026-07-28`; craft-libs `mcp-server` at `110d4a7` announces `2025-06-18` (and accepts `2025-06-18`, `2025-03-26`, `2024-11-05`). NoteCraft adds nothing of its own on top, so the fix is a change in craft-libs `mcp-server`, then a `rev` move in its own PR here. No code change in NoteCraft.
- **Done (US-L0-13):** the parity catalog counts `ui.*` features (registered and enabled in an off-screen window session) in the same total and rising floor as headless ones; the checklist marks UI-only features "UI". `ui.openWorkspace` and `ui.createWorkspace` are not enabled while they answer "not available yet". The CLI = MCP surface test stays headless-only.
- **Missing:** MCP server;
  benchmark harness; surface parity test; Markdown parser prototype; hostile-parameter sweep; the
  egui window and the web build of the app.
- **Stories:** US-L0-02 to US-L0-14. The `.craft` project format is not settled
  ([storytold/artcraft#2131](https://github.com/storytold/artcraft/issues/2131)), so workspace access
  goes behind an interface.

## M1 — Pages, core (L1a)

### 2. No blocks, links or search; the window shows no pages (F, FF, U)
- **Done (US-L1-01):** `page.create`, `page.rename`, `page.trash`, `page.restore`, `page.delete`, `page.emptyTrash`, `run --script`, engine `Kind::Id`, short ids, slugs, minimal order keys and a front-matter subset ([ADR 0014](adr/0014-pages-on-disk.md)). **Still open there:** the window's page list and `ui.trash` (US-L1-24, G2-12/13; so F-PG-03 is not covered yet), `trashRetentionDays` auto-purge (read and ignored), mentions in `page.rename` (`updatedMentions` is `[]`), attachments in `page.delete` (`removedAttachments` is `[]`), repair of equal or unusable order keys (US-L1-02, G2-15), and an index instead of a scan per command; no bound on the total bytes a delete or emptyTrash keeps in history and journal (the before-bytes are kept for undo; a cap is planned).
- **Done (US-L1-11):** raw blocks for every unmapped part, a bounded front matter reader, adopted pages with derived ids in memory, the first-write front matter and `notices` on `workspace.open` ([ADR 0015](adr/0015-lossless-markdown-and-adopted-pages.md)). **Still open there:** `page.list`, rescan and the watcher (US-L1-02, US-L1-13), merge of two clones and page-less folder nodes (US-L1-17), `Id::derived` in `model` (US-L1-17; today `engine::adopted_id`), the bit layout of the derived id awaits the spec room's confirmation, the stem-as-title rule is provisional (G2-48), the reader moves to craft-libs when it has one (rule 9, G2-47), no block-edit command yet (US-L1-03), `page.create` `after` an adopted page is `unsupported` (no order key).
- **Done (US-L1-02, engine half):** `page.list`, `page.move` (subtree, order keys with repair, link rewrite, one undo step), `Kind::IdOrNull`, `model::order::place`, `md::links` ([ADR 0016](adr/0016-page-tree.md)). **Still open there:** the tree panel, drag and drop, `ui.openPage`, `ui.sidebar` and the keyboard (AT-L1-02-d; US-L1-24, the same split as `ui.trash`, so F-PG-04 is covered by commands but has no window), `updatedOrder` is an extra result field pending the spec room (G2-15), the watcher and conflict detection (US-L1-13), attachment commands and the attachment index (US-L1-06; links to `attachments/` files are already rewritten, gate 2.2), links from and to rows and database pages and "a row moved out of its database" (L2: a database folder moves with its page as plain files, and a page cannot be moved into a page whose folder holds `database.md`), a move reads every page that mentions a moved name (no index); links a move cannot rewrite (links with a query, escapes the parser reads differently from their bytes) are reported as `links_not_rewritten` notices but not repaired; a link that percent-escapes plain letters of a moved name is not found by the text filter and not rewritten; `Ctx` searches its staged list linearly: **index staged changes by path in `Ctx`** (a move of tens of thousands of files is quadratic).
- **Done (US-L1-30):** `page.renameFile` (file and child folder take the slug of the title, links rewritten, one undo step) and its palette entry. **Still open there:** as for `page.move`, links written inside database folders (`database.md`, rows) are not rewritten (L2); a rename that differs only in letter case takes two commits through a `-renaming` name, so a crash between them leaves the page under that name (nothing is lost; running the command again finishes); it is tested against a file system that ignores case in memory only, not on macOS or Windows. Where names ignore case, the child folder can keep its old spelling when it is not emptied by the rename (an empty folder already at the new name, or one holding a dot folder or an empty folder during a case-only rename): no file is lost, but the page then shows no children until the folder is renamed by hand.
- **Done (US-L1-16):** `page.setIcon` (one emoji or `null`; a small table of our own from Unicode 16.0, no new dependency) and `page.duplicate` (with the subtree, one undo step); the tree and the page heading show the icon. **Still open there:** the palette duplicates a page without its children (`withChildren` is for the CLI, MCP and control channel); no tree context menu or shortcut; a database below a duplicated page is refused until L2 (US-L2-01); attachments are shared, not copied; loose files in a page's folder are not copied: since spec gate-2.13 the links by path of a copy are rewritten (as `page.move` does) to reach the originals, and `links_not_rewritten` is left for those that cannot be, such as a link with a query; the emoji table and the flag list must be updated with each Unicode version. The pinned egui fork does carry emoji fonts (`monochrome_emoji_fonts`, and eframe's `system_fonts`), but they are off on purpose until the owner decides on a font through craft-fonts, after a licence check. Until then the window draws a neutral marker, with the tooltip "emoji font not available yet", in place of an icon it cannot draw (the accessible name keeps the real character); an emoji typed in a title or in the palette is still drawn as a placeholder box. The web build shows icons as they are, relying on the browser's glyph rasterizer (not tried).
- **Done (US-L1-19):** two clones that insert or move at the same place merge without conflict and agree (equal keys by id); keys grow with the logarithm of the number of appends or prepends. **Settled by spec gate-2.13 (AT-L1-19-c):** `page.create` with `after` places the new page exactly after the one named, rewriting neighbours as `page.move` does and listing them in `updatedOrder`; the search for room goes past 64 neighbours, up to all siblings. **Still open there:** repeated inserts between the same two keys add up to one character every five inserts (about 5,000 before the 1,000-character limit, then neighbours are rewritten; past 64 neighbours the search only tries runs that reach back, forward or both ways, so it may rewrite more than the strict minimum).
- **Done (US-L1-17):** folders without a page in `page.list`, mergeable first writes, dot folders left out of counts and sweeps, `workspace.rescan` ([ADR 0015](adr/0015-lossless-markdown-and-adopted-pages.md), amendment). **Still open there:** of two first writes to one adopted file only two body edits merge cleanly: rename and body, move and body, and rename and move still conflict in Git; (spec gate-2.13 settled `created`: a first write adds `id` and `title` only); the id of a folder without a page changes when a parent moves (ids held by an agent or an index go stale), and an unrelated move can create such a folder's file (`Loose.md`) to give it an order key, both pending the spec room and relevant to the US-L1-10 index; a folder or file whose name the store refuses (`Meeting: notes`, `con.md`, a trailing dot) is silently left out of the tree and of rescan, with no notice (separate follow-up), and moving or deleting a page that holds such a folder fails; `Id::derived` still lives in `engine`; rescan has no notice for dropped undo steps, no file watcher and no `ui.*` entry (US-L1-13); a folder that holds only a database is not listed (L2); rescan can miss a change to a file over 64 KiB that keeps size, modification time and the first 64 KiB; F-GT-03 and F-GT-06 stay uncovered until US-L1-13 and US-L2-14.
- **Done (US-L1-22):** `page.setMarkdown` and source mode (`ui.sourceMode`). **Still open there:** conflict markers (a conflicted file, or a text that holds markers) are refused until US-L1-13; closing the window does not ask about an unsaved text; source mode is slow on very large pages (measured at 10 MiB in a test build: about 3 s to open, 3 s per keystroke) and the editor keeps up to 100 full copies of the text for undo.
- **Done (US-L1-10, US-L1-20):** `search.query` (ranking, snippets, phrases, last-word prefix) over an in-memory index, folding of case and of the accents of Latin, Greek and Cyrillic letters with the marks of other scripts (Arabic, Hebrew, Indic) kept (settled by gate-2.12, D-61), the index built in the background when the app opens a workspace, and title search in the pages palette. **Still open there:**
  - **AT-L1-10-d / ENF-04 ("< 100 ms") holds on a built index only.** Building it takes about 3 to 3.5 s for 10,000 pages (`cargo xtask bench --search`, dev profile, in memory, without reading the files). The app builds it on its own thread at opening, and the palette finds titles meanwhile; but each CLI `search.query` and the first `search.query` of an MCP server build it first, and a `search.query` sent to the app while it builds waits on the window thread.
  - **AT-L1-10-e is not met in CI until valgrind is installed** (workflow PR to come): only the work counters gate there, and they count items and bytes, so slower code passes.
  - No watcher (US-L1-13): a file changed outside is found as it is after `workspace.rescan` or a reopening.
  - No on-disk index (`.cache/`, US-L2-14); folding is our own, not craft-i18n, and words are not UAX #29 (Han and kana are one word per character, Thai and Lao runs are one word); an inline code span that runs over two lines is not kept verbatim; no recent pages on an empty palette query (no MRU); opening a result does not scroll to or highlight the match (the editor shows no text); `database` answers `unsupported`, property values and database titles and rows are not indexed (L2); the MCP `search` tool alias is not added; the command palette lists `search.query` disabled (use `Mod+P`), as it has no place to show results.
- **Missing:** the folder tree of pages, the block editor, links and backlinks, lossless
  Markdown, pages through MCP, the application shell and keymap.
- **Stories:** see [roadmap.md](roadmap.md#m1--l1a-pages-core).

## M1.5 — Pages, robustness and finish (L1b)

### 3. No resilience to merges and external edits; no accessibility or themes pass (S, U)
- **Stories:** see [roadmap.md](roadmap.md#m15--l1b-pages-robustness-and-finish).

## M2 — Databases (L2)

### 4. No databases (F, FF, P)
- **Stories:** see [roadmap.md](roadmap.md#m2--l2-databases).

## M3 — Views (L3)

### 5. No board, list or calendar views; no Tasks template (F, U)
- **Stories:** see [roadmap.md](roadmap.md#m3--l3-views).

## M4 — Interop (L4)

### 6. No import or export (FF)
- **Stories:** see [roadmap.md](roadmap.md#m4--l4-interop).

## Later (L5, V2)

Agent-specific processes, in-app conflict resolution and the server edition (several users,
login, web UI) are backlog, not gaps of v1.

- **Gate 2.1 follow-ups (fix/gate-2-1):** `crates/store/src/count.rs` (item count) still finds `trashed` with its own front matter scan: it does not yet know that `trashed: false`, `null`, `~` or empty means not trashed, nor the divider rule of file-format §4.0 (outside the crates of that fix; to align with the engine's reader or, better, to share one in `md`).

- **Actor (fix/l0-10-actor, ADR 0017):** every `Session::run` call carries an actor, kept in the undo step and the journal and never in an item file. Missing: the change feed that reads it (AT-L1-13-f); the exact place of the per-request client info in MCP revision 2026-07-28 (the server reads `params.clientInfo` and `params._meta.clientInfo`, then `initialize`); a journal is written only for commits of two or more files, so a single-file commit has its actor in the undo step only.

- **Done (US-L1-24, application shell):** sidebar tree with drag and drop and keyboard, editor area (block editing since US-L1-03 phase B), status line, command palette, trash view, `ui.openPage`/`ui.sidebar`/`ui.palette`/`ui.trash`/`ui.focusNext`/`ui.focusPrevious`, `ui.screenshot` without `path`, `workspace.open` from the channel updates the window, sizes/spacing/type from theme tokens ([ADR 0013](adr/0013-desktop-window-and-offscreen-capture.md) items 13 to 19). **Still open there:** real Open…/Create… dialogs (`rfd`, licence check first) and `craft-i18n` wiring (`tr()` is still the identity); the palette cannot ask for non-string parameters (`page.move` needs a destination picker, "Move to…"); F2 rename and Delete in the tree; rows are not shown in the tree and `Untitled` is the display name of an empty title; the whole tree is reloaded after each command (`page.list` depth 64, no incremental update); no live file watching (US-L1-13: changes made by the CLI or MCP appear when the workspace is opened again); the narrow threshold and sidebar width are derived from `size.dock.column` (craft-theme has no sidebar token); `ui.mode` and `ui.setTheme` (US-L1-27), `ui.shortcuts` and the keymap file (US-L1-25) and the slash menu (US-L1-07) are later stories. **Shortcuts per spec gate-2.5 (fix/shell-shortcuts):** the palette is `Mod+Shift+P` (commands) and `Mod+P` (pages); `Mod+K` is free for the editor's link field (US-L1-14). Not yet: recent items first in the pages palette (US-L1-10 left it open, see above), the "Move to…" picker on `Mod+Shift+M` (the shell binds nothing there; `page.move` stays disabled in the palette).
- **Heading keys and AltGr (fix/heading-shortcuts, SPEC §5.1.4 and §12.3):** headings are `Cmd+Alt+1…3` on macOS and `Ctrl+Shift+1…3` elsewhere, by the digit key; a press that typed a character runs no shortcut, and off macOS no `Ctrl+Alt` press does. **Still open there:** where a system reports AltGr as Ctrl+Alt to the toolkit, the pinned egui-winit sends no text event while Ctrl is held, so nothing runs but nothing is typed either (winit takes AltGr out when it knows the layout has it); that needs a change in the storytold/egui fork. Not tried on a real Windows keyboard. These keys are not yet in a keymap the help lists (US-L1-25).

- **Text blocks (US-L1-03 phase A, ADR 0018):** `page.get` on a conflicted page returns the `conflict` error only, not both sides (US-L1-13). Block ids and the selection live in one session, so the CLI (one command per process) cannot run the text commands; use MCP or the app. Not done: cross-block selection (US-L1-23), `block.move`, grapheme clusters beyond the approximate rule.

- **Settled by spec gate-2.7 (US-L1-03, ADR 0018 item 3):** the empty paragraph (`&nbsp;`), the empty heading (`##`), trailing spaces as typed and the block-start escapes, including text that looks like a written form, are in file-format §4.5 and done in `crates/md/src/text.rs`. Still refused as `unrepresentable`: a carriage return in the text. `expectedRev` is on every `block.*` command. F-DB-03 (rows are L2) and F-BL-05/08/09 (quote, divider and toggle blocks do not exist yet) are in `NOT_YET` with a reason shown in the checklist. From the CLI only `page.get` and `block.insert` are usable (block ids and the caret are per process). Block ids of a page version the table (512) forgot are `not_found`; covered by a test.

- **Block editor (US-L1-03 phase B):** paragraphs and headings 1 to 3 are edited in the window by key and click. **Open:** input-method composition (CJK and the like) is not switched on for the block widgets; selection stays within one block (US-L1-23); no word movement with the arrows (word delete works); copy and cut take the selected Markdown only (with nothing selected they say "not available yet"), as do pasting several lines and line breaks inside a block (US-L1-23); heading 3 and the body differ by size only slightly, egui's default fonts have no bold; the caret does not blink; accesskit reports every paragraph and heading node as read-only, so editability is said in the node's description; every block is laid out each frame (no virtualisation, ENF-04); each keystroke (arrows included) runs a command and then `page.get`, and both scan the whole workspace (no index yet); the raw blocks cannot be edited as text.

- **Settled by spec gate-2.13 (indented blocks after a list, SPEC "Delete blocks"):** when the block taken away kept its neighbours apart, the next block is rewritten in its normal form (no indentation, indented code as fenced code); this covers a list kept raw and a footnote before the gap. `unrepresentable` is left for a block kept as written that has no indentation to lose (a list kept raw following another one). A list rewritten this way after joining another is written with `-` marks.

- **Done (US-L1-12, pages through MCP):** `section.replace`, `page.get` `format: "outline"` and `section`/`headingIndex`, the tools `read_page`, `write_page`, `update_section`, and the `untrusted` marking on every tool result that carries user text. **Still open there:** a page whose front matter cannot be read is not replaced by `write_page` (repair it in source mode or with `page.setMarkdown`); `createIfMissing` (L3) answers `unsupported` when the heading is missing; there is no `search` tool yet: `search.query` runs through `execute` (the marking covers `title`, `snippet` and `breadcrumb`); MCP resources (`notecraft://page/{id}`) are not served, and must mark their text when they are.

- **Lists and to-dos (US-L1-04):** bulleted, numbered and to-do items are blocks, nested up to 32 levels. **Open:** `block.indent` on a paragraph answers `disabled` (SPEC §5.1.4 also nests paragraphs; the list model holds items only); a list with anything but inline text in an item (second paragraph, code, quote, numbered to-do) stays one raw block; a list inside a quote or toggle is part of that raw block; a list change that cannot keep the source bytes writes the whole list in the canonical form, which changes markers, drops blank lines and can join a neighbouring list: seen when two markers are on one line (`* - a`) and when `block.indent` puts an item under the last item of a list with another marker (`* keep`, blank line, `- t`, `- u`); every change to a list rewrites and re-reads the whole list and page: one `text.insert` measured about 25 ms with 5,000 items and 550 ms with 100,000 (test profile, one machine; 7 ms with 5,000 paragraphs), slower again in the window, which reads the page after each keystroke. The session remembers at most 1,048,576 block ids (and always the current page version), so very large pages keep few older versions: an undo far back gives their blocks new ids.

- **Inline formatting (US-L1-14):** bold, italic, strikethrough, inline code and links are toggled on a selection and drawn in the editor. **Open:** the shipped fonts have no bold face, so bold text is painted twice, half a stroke apart; the delimiters and link addresses stay visible (muted), in every block, not only the one being edited; marks for the next typed text (no selection) are not available and the window says so (`text.toggleMark` answers `disabled`, as commands.md says, against SPEC §5.1.5); `Mod+K` takes a URL only, the page search of the field comes with US-L1-09 (`text.setLink` takes `page` already), and `@`/`[[` are US-L1-09 too; a link cannot be opened from the editor; some overlaps inside a word cannot be written in Markdown and are refused (`unrepresentable`); a change to a block writes its marks with `**`, `*`, `~~` and backticks, whatever it used before; a paragraph node is not one whose text selection platform accessibility layers pass on, so the selected text is also said in its description.
