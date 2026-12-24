# 2026-12-24 — fix: heading shortcuts and AltGr

Typing `~` or `#` with AltGr no longer turns a block into a heading. Headings are `Cmd+Alt+1…3` on macOS and `Ctrl+Shift+1…3` elsewhere, on the digit keys whatever the layout. A key press that typed a character runs no shortcut, in the block editor and in source mode. Tab in a paragraph now stays in the text and says why nothing was nested; Escape then Tab, or F6, leaves.
