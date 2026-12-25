# ADR 0013: Desktop window and off-screen capture

Status: accepted (US-L0-07). Reversible.

## Decisions

1. **Start.** `notecraft app` opens the window, and so does `notecraft` with no argument
   (commands.md §9.1; owner decision of 2026-12-07; it was a usage error until then). A start that fails (no display, no usable graphics) exits 1 with one
   error object (`details.reason: window_start`) naming what to check; a panic inside the graphics driver
   is caught and reported the same way. `run` and `mcp` need neither.
2. **Toolkit.** egui and eframe 0.37 (wgpu, accesskit, x11, wayland), from the suite's egui fork at the
   commit craft-libs `110d4a7` uses (`[patch.crates-io]`, with the fork's winit), so `craft-theme`'s colour
   types and egui's are one type. Only `ui-egui` and the `cli` app crate may reach them (`UI_ALLOWED` in
   `xtask/src/layers.rs`); `cargo xtask wasm` does not build either.
3. **Commands.** `ui.openWorkspace`, `ui.createWorkspace` and `ui.screenshot` are `CommandSpec`s registered by
   `register_commands` into the window's registry; buttons dispatch by id (rule 14). Through a headless session
   they stay disabled (`reason: headless`, ADR 0009 #9), so the builtin registry and the parity catalog do not
   change: F-UI-01 is covered only in the window's registry (a test says so).
4. **Open / Create are placeholders.** No folder picker (`rfd`) yet; both commands answer `unsupported`
   (`not_available_yet`) and the window says so in a polite live region (rule 15).
5. **Off-screen capture without a GPU.** `capture::render` runs the UI for three frames on a bare
   `egui::Context` and draws egui's triangles with a small CPU rasteriser (nearest-texel sampling, premultiplied
   blending like egui's default), then `craft-png` encodes. This works in CI and over SSH, and does not depend on
   a software Vulkan driver the way a wgpu screenshot would. Limits: 8192 per side, 3840x2160 pixels, scale 0.25-8.
   `ui.screenshot` writes only below the window's write root: relative path, plain components, folder
   canonicalised inside the root; without a root it is refused.
6. **Theme.** Colours come from `craft-theme` tokens (suite default theme, light or dark) mapped to egui visuals;
   controls also get an edge so colour is not the only signal.
7. **Accessibility.** Buttons are plain egui buttons: role Button, name equal to the visible label, Tab moves
   egui focus, Enter activates. Tests read the accesskit tree through `egui_kittest`.

## Addendum: the control channel (US-L0-09)

8. **Start.** `notecraft --control PORT [--automation-write-root DIR]` opens the window (as `app`) and listens on
   `127.0.0.1:PORT`, loopback only. The port is bound before the window opens: a port in use exits 1 with
   `details.reason: control_start` and `details.port`, the message names the port, no window opens and no other port
   is tried (craft-libs' `bind_with_fallback` is deliberately not used). Port 0 is a usage error on the command line
   (tests use it through `ControlConfig`). `ui.screenshot` writes only below `--automation-write-root`.
9. **Token.** craft-libs `craft-control` (rev 110d4a7, no `agents` feature): `new_token` (32 random bytes, hex),
   `App::write_token_file` (`<PORT>.token`, user-only permissions) in `NOTECRAFT_CONTROL_DIR`, else
   `notecraft/control` in the user's data folder, and `tokens_match` (constant time). The file is removed when the
   app ends. craft-libs' `Hub` is not used: its wire (a token in every request, string errors) differs from the
   NoteCraft spec (commands.md §9.2), so only its token pieces are reused.
10. **Wire.** JSON lines. The first line must be `{"id", "method": "auth", "params": {"token"}}`; anything else (a
    wrong token, a command, bad JSON, an empty line) is answered `{"ok": false, "error": {"code": "unauthorized",
    "message": "authentication required", ...}}` and the connection is closed, with no hint of which part was wrong.
    Then `{"id", "method", "params"}` gives `{"id", "ok": true, "result"}` or `{"id", "ok": false, "error": {code,
    message, details}}` (the engine's error object). Lines are limited to 1 MiB, 16 connections, 5 s to authenticate.
    `unauthorized` is a channel-level code outside commands.md §1.1's list.
11. **Dispatch.** Server threads only read lines and queue a request; the window thread (`ControlHost::poll`, every
    frame and every 50 ms) owns the `Session` and the `NotecraftApp` and answers. `ui.*` ids run in the window, the
    rest in the session, so the channel and the window write through one session: writes are serialised and none is
    lost (AT-L0-11-a through the app's engine). The session waits at most 200 ms for another process's workspace lock
    (`UI_LOCK_WAIT`), then answers `disabled`/`locked`, so the window never freezes on the lock. Methods: `engine.execute`
    (`command`, `params`), `engine.commands`, `ui.screenshot`, `ui.inspect` (the accessibility tree as JSON), any other
    name as a command id. `workspace.inspect`, `ui.click`, `ui.key`, `ui.text` answer `disabled` with
    `details.reason: "notImplemented"` until US-L1-29 (rule 15), which made them act (2026-12-25).
12. **Limits.** The channel is not confined to automation roots (it is the person's own session, behind a token only
    they can read); `ui.screenshot` without `path` is refused by the command's schema (spec: `path?`).

## Amendment: the application shell (US-L1-24)

13. **Layout.** With a workspace open the window is a sidebar (page tree), an editor area and a status line (workspace
    name, page count, notice count, save state, last message), plus the command palette as an overlay. Regions are
    laid out from `Metrics` (read from `craft-theme` tokens: `size.dock.column`, `size.bar.status`, `space.gap`,
    `space.pad`, type sizes, `stroke.focus`) with a gap between them, so none intersects another. Below
    `narrow_below` (twice the sidebar width) the sidebar collapses to a "Show pages" toggle and, when shown, takes
    the place of the editor. Without a workspace the empty state stays.
14. **The app owns the session.** `NotecraftApp` holds the `Session`; `ControlHost::new` hands its session to the app.
    `run_as` runs `ui.*` in the window and everything else in the session, reloads the tree, the open page and the
    trash after any mutating or `workspace.*` command (so a `workspace.open` from the control channel updates the
    window), and says an error in the status line, a polite live region. Panels only call `run_command` (rule 14).
15. **Focus model.** The tree has one tab stop (roving focus on its cursor row), rows are `TreeItem` nodes with level,
    expanded and selected state; arrows move, Right/Left expand, collapse or go to child/parent, Enter opens,
    `Alt+Shift+Up/Down` reorder through `page.move`, drag onto a page runs `page.move` (last child; a drop onto the
    page itself or its own subtree shows `NotAllowed`). The page region is a focusable read-only `Document`. `ui.focusNext`
    (`F6`) and `ui.focusPrevious` (`Shift+F6`) move egui focus around the ring tree, page, status line (a focusable
    `Status` node); `ui.palette` takes `mode` (`pages`, the default, or `commands`): `Mod+P` opens `pages` mode,
    `Mod+Shift+P` (the registry shortcut) opens `commands` mode, and `Mod+K` is left to the editor's link field (SPEC
    §5.1). In `pages` mode a first `>` or `Mod+Shift+P` switches to `commands`. Pages mode lists live page titles at any
    depth, filtered by case-insensitive subsequence, Enter runs `ui.openPage`; no recent-items ordering yet (US-L1-10).
    The palette focuses its input and Escape puts focus back where it was. Shortcuts of the registry run when the command needs no
    parameters the window cannot supply. `ui.inspect` and `ui.screenshot` re-ask the remembered focus on their fresh
    context, so the tree they return shows what the window shows.
16. **Palette.** Lists every registered command with its shortcut, filters by typing, runs `Ready` commands on Enter,
    asks for string parameters one at a time, takes a `page` id from the tree's cursor, and lists any other command
    disabled with the reason (`page.move` needs a destination picker, `page.delete` and `page.restore` live in the
    trash view). `ui.inspect` and `ui.screenshot` are not listed (automation only).
17. **Read-only page.** `ui.openPage` shows the title and, when the engine has `page.get`, the Markdown text, read-only
    ("read-only until block editing arrives"). Until `page.get` exists the area says the text cannot be shown yet.
18. **Trash.** `ui.trash` lists trashed pages with Restore and Delete forever (second click confirms) and Empty trash,
    through `page.restore`, `page.delete`, `page.emptyTrash`; it says automatic purge (`trashRetentionDays`) is not applied.
19. **`ui.screenshot` without `path`** returns `{mime, base64, width, height, bytes}` (at most 4 MiB of PNG, else
    `invalid_params`); with `path` it writes below the write root as before. This closes the `path?` gap of item 12.
20. **Coverage and review fixes.** `ui.openPage` is enabled for the parity catalog only when the registry has `page.get`
    (the editor cannot show a body without it, rule 15), so F-UI-02 stays unchecked. The palette is a `Dialog` named
    "Command palette"; its input gets focus back after every Enter and its entries are named by their label first.
    Corner radii, hairlines and the palette row count come from `Metrics` (`shape.radius`, `stroke.thin`). After a
    restore or delete in the trash view, focus goes to the next row, else the "Trash" heading.
