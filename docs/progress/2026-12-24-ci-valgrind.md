# 2026-12-24 — The instruction counts are gated in CI

`cargo xtask bench` compares the instructions of text folding, Markdown parsing and the search query with the baseline when valgrind is there. The Linux runner now installs it; before, the gate said it did not run and passed.
