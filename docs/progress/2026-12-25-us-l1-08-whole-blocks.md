# 2026-12-25 — US-L1-08: blocks without text take the focus

The arrows stop on a divider and on a block shown as source, which say what they are. `Mod+Shift+Up/Down` moves the focused one, Delete and Backspace remove it, Enter adds a paragraph after it, and its menu opens as any block's. `select.set` with `from` and `to` 0 chooses such a block as a whole; the text commands stay disabled there. A refused move names the neighbour in the way by its first line, not by an id.
