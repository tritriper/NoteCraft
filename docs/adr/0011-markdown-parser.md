# ADR 0011: Markdown parser

Status: accepted (US-L0-14)

Decision: `notecraft-md` uses `pulldown-cmark` 0.13 (`default-features = false`) to find top-level block spans; the file text stays the source of truth and an unedited block is re-emitted from its source bytes, not from a model.

## Measurements

Corpus: 200 generated files, 56 148 bytes (`crates/md/tests/it`), the same files for every candidate. A candidate "round-trips" when its reported top-level block spans are ordered, in bounds, on `char` boundaries and gaps plus blocks rebuild the file. Time is one pass over the corpus, release build, mean of 20.

| Candidate | Round trip | Blocks / kinds | Parse time | Crates below it (normal) | Licence |
|---|---|---|---|---|---|
| `pulldown-cmark` 0.13.6 (offset iterator) | 200 / 200 | 1300 / 11 | 1.8 ms | 3 (`bitflags`, `memchr`, `unicase`) | MIT |
| `comrak` 1.2.0 (source positions) | 175 / 200 | 1397 / 11 | 4.5 ms | about 19 | BSD-2-Clause |
| `markdown` 1.0.0 (mdast positions) | 200 / 200 | 1405 / 11 | 19.8 ms | 1 (`unicode-id`) | MIT |
| craft-libs `craft-markdown` (rev 110d4a7) | not measured | not applicable | not applicable | `craft-flow`, `craft-html`, `craft-wordmodel` | craft-libs |

Dependency licences: `bitflags` MIT OR Apache-2.0, `memchr` Unlicense OR MIT, `unicase` MIT OR Apache-2.0 (each has an alternative on the allowlist).

## Why

1. `craft-markdown` (rule 9: reuse first) converts a CommonMark subset to a word model and back. It keeps no source spans and its writer produces canonical text, so it cannot return an unedited block's original bytes (file-format.md §1.3) and it drops what its model has no place for (unknown Markdown, §1.6). It fits rich-text import and export, not the file round trip. A later story may still use it for inline content.
2. `comrak` gives line and column positions only: converting them to byte offsets is our code, and 25 of 200 files failed (CR-only line endings and end positions). It is also 2.5 times slower and pulls about six times the crates.
3. `markdown` (markdown-rs) is correct on the corpus but 11 times slower than `pulldown-cmark`, and builds a full tree we do not need for block spans.
4. `pulldown-cmark` gives exact byte ranges for every block, handles LF, CRLF and CR, has GitHub alerts, tables, task lists and YAML metadata blocks, and is the smallest and fastest. It builds for `wasm32-unknown-unknown` (`cargo xtask wasm` stays green).

## Consequences

- Lossless by construction: spans partition the file; gaps (blank lines, trailing spaces between blocks, link reference definitions) are kept verbatim. The corpus and every-prefix tests guard it.
- Block coverage (§4.5): front matter, paragraph, heading, list (bullet, numbered, to-do), quote, callout, code, divider, table, toggle (an HTML block starting `<details`), other HTML. Images, files and embedded views (`notecraft:view` link titles) are paragraphs at this level; classifying them is for the story that maps blocks to the model. Anything else is `Other` and never altered.
- Inline structure is not parsed here. Rendering an edited block back to canonical Markdown (§8) is not part of this prototype.
- Open point: where `pulldown-cmark` and GitHub disagree on a construct, the span list stays lossless; only the kind may be off.
