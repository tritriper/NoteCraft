# ADR 0013: Desktop window and off-screen capture

Status: accepted (US-L0-07). Reversible.

## Decisions

1. **Start.** `notecraft app` opens the window. `notecraft` with no argument stays a usage error (exit 2,
   now naming `app`): the earlier acceptance test of US-L0-05 pins that, and a window must never open
   by accident from a script. A start that fails (no display, no usable graphics) exits 1 with one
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
