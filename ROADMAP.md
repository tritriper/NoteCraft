# NoteCraft roadmap

**Stage: pre-alpha** · M1 Pages done · next: M2 Databases

> **Last reviewed:** 2026-11-25 · **Last updated:** 2026-12-25 · **Change:** minor (M1 and M1.5 closed, spec gate-2.20)

NoteCraft is the Craft suite's pages, databases and tasks app: one app with three modes over one
data model, local-first, Git as its history and sync layer, agents as first-class users. This page
is the summary. The detail is in:

- [`docs/roadmap.md`](docs/roadmap.md): milestones M0–M5 (= lots L0–L5), their exit criteria and user stories
- [`docs/gaps.md`](docs/gaps.md): everything known to be missing, by milestone
- [`docs/architecture.md`](docs/architecture.md): how it is built
- [`docs/adr/`](docs/adr/): decisions and their reasons
- [`docs/progress/`](docs/progress/): the progress log, one fragment per change

## Where we are

| Milestone | Status | Stories done |
|---|---|---|
| M0 Foundations (L0) | done | 14 / 14 |
| M1 Pages, core (L1a) | done | 21 / 21 |
| M1.5 Pages, robustness (L1b) | done | 8 / 8 |
| M2 Databases (L2) | planned | 0 / 20 |
| M3 Views (L3) | planned | 0 / 6 |
| M4 Interop (L4) | planned | 0 / 7 |
| M5+ Backlog (L5, V2 server edition) | backlog | — |

M1 is done: pages in a tree, a block editor with every L1 block, links and search, copy and paste,
source mode, external changes and merges, themes, accessibility, and the same commands through the
CLI, MCP and the control channel, all behind `cargo xtask ci`. It has been tested on the
accessibility tree and off screen; a trial on real desktops is still to come. Stories are built one
at a time from the behaviour spec (now gate-2.20), each as a PR to `dev`; `dev` goes to `main` at
the end of each lot.

## Progress log

Each change adds one file to [`docs/progress/`](docs/progress/) named `YYYY-MM-DD-<story-id>.md`
instead of editing this page, so parallel branches don't conflict (shared rule 19). Latest:

- 2026-12-25 — [M1 closed](docs/progress/2026-12-25-l1-close.md)
- 2026-12-25 — [US-L1-26: editor accessibility](docs/progress/2026-12-25-us-l1-26.md)
- 2026-12-25 — [US-L1-29: control-channel input methods](docs/progress/2026-12-25-us-l1-29.md)
- 2026-12-25 — [US-L1-27: themes](docs/progress/2026-12-25-us-l1-27.md)
- 2026-12-25 — [US-L1-25: keymap and shortcut help](docs/progress/2026-12-25-us-l1-25.md)
- 2026-12-25 — [US-L1-28: welcome screen and sample workspace](docs/progress/2026-12-25-us-l1-28.md)
- 2026-12-25 — [US-L1-23: copy and paste blocks](docs/progress/2026-12-25-us-l1-23.md)
- 2026-12-02 — [M0 closed](docs/progress/2026-12-02-l0-close.md)
- 2026-12-02 — [US-L0-13: parity counts ui.* features (gate-1.8)](docs/progress/2026-12-02-us-l0-13-gate-1-8.md)
- 2026-12-02 — [US-L0-09: control channel](docs/progress/2026-12-02-us-l0-09.md)
- 2026-12-02 — [US-L0-12: corpus sizes (gate-1.7)](docs/progress/2026-12-02-us-l0-12-gate-1-7.md)
- 2026-12-01 — [US-L0-07: empty egui window and off-screen capture](docs/progress/2026-12-01-us-l0-07.md)
- 2026-12-01 — [US-L0-12: benchmark harness and synthetic corpus](docs/progress/2026-12-01-us-l0-12.md)
- 2026-12-01 — [US-L0-14: Markdown parser prototype and round-trip corpus](docs/progress/2026-12-01-us-l0-14.md)
- 2026-12-01 — [US-L0-13: surface parity test and parity catalog](docs/progress/2026-12-01-us-l0-13.md)
- 2026-12-01 — [US-L0-08: hostile-parameter sweep](docs/progress/2026-12-01-us-l0-08.md)
- 2026-12-01 — [US-L0-06: minimal MCP server](docs/progress/2026-12-01-us-l0-06.md)
- 2026-11-29 — [US-L0-05: minimal CLI](docs/progress/2026-11-29-us-l0-05.md)
- 2026-11-27 — [US-L0-04: stable identifiers](docs/progress/2026-11-27-us-l0-04.md)
- 2026-11-27 — [US-L0-02: session, undo/redo and command registry](docs/progress/2026-11-27-us-l0-02.md)
- 2026-11-26 — [Docs and workflow aligned with spec draft 2](docs/progress/2026-11-26-docs-draft-2.md)
- 2026-11-25 — [US-L0-01: repository scaffold](docs/progress/2026-11-25-us-l0-01.md)
