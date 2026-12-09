# ADR 0018: Text blocks, block ids and the selection

Status: accepted (US-L1-03, phase A)

Decision: paragraphs and headings 1 to 3 are edited as text over the lossless document of ADR 0011; the session holds block ids, the one selection and the typing state, none of it on disk.

1. **Text model.** A text block is a kind (paragraph, heading 1 to 3) and its inline Markdown source text (marks are not parsed, US-L1-14). Headings 4 to 6 and every other block are raw and never altered. ATX and setext headings are read; a changed heading is written ATX.
2. **File is the truth.** Before a block is written, `render_text` checks that it reads back as the same block. Text that would read as another block (a lone `#`, `- x`) gets a backslash in front, and the block's text then includes it; text that cannot read back (a blank line inside a paragraph, a line break in a heading) is `invalid_params` (`details.reason`: `unrepresentable` or `line_break`). The caret moves with the backslash.
3. **Empty paragraph** is written `&nbsp;` (an empty block cannot exist in a file) and reads back as empty text. **Trailing spaces** typed at the end of a block are kept, so a space typed before the next letter survives; this departs from file-format §8 ("no trailing spaces") for text the user has just typed.
4. **Edits to the document.** `Document` gets insert, remove and replace by position. Blocks that followed each other when read keep the text between them; other neighbours get one blank line; one final newline; CRLF kept when the whole file uses it. A document that did not change is written as read.
5. **Block ids** are session ids, kept in a table by (file, digest of its bytes). Undo restores the bytes and so the ids; a change from outside gives new bytes and so new ids, and old ids are `not_found`. Undo of a page changed outside is already refused (`conflict`).
6. **Selection** is session state (`select.set`), one for the session: page, block, character offsets. It is not an undo step. A failed command, or batch, puts it back as it was. Text commands without a caret, or whose block is gone, are `disabled` (`no_caret`).
7. **Typing steps.** `text.insert` joins the previous undo step when the block, the caret and the step are the same, the pause since it is at most 1 s on the session's injectable `Clock`, and the step does not already hold 20 characters when the new text starts a word. Any other mutating command, a selection change and undo end the step. A Markdown shortcut makes two steps from one command: the typed space (joined to the typing step) and the conversion.
8. **Characters.** Offsets are Unicode scalar values. A `char` delete removes an approximate grapheme cluster (a base character with its accents, variation selectors, skin tones and joined parts); full cluster rules need `unicode-segmentation`, not added.

Consequences: a CLI process has one command per session, so the text commands need the MCP server or the app (the CLI reaches `page.get` and `block.*`). A literal `\#` typed by the user at the start of a paragraph counts as the shortcut marker.
