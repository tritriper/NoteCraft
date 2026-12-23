# ADR 0012: Benchmark harness and synthetic corpus

Status: accepted (US-L0-12). Reversible.

## Context

ENF-04 sets performance budgets (10,000-page workspace, 100,000-row database), "to be confirmed by
measurement in L2". US-L0-12 needs reproducible benchmarks on synthetic workspaces and a CI failure
on a 15 % regression of a hot function.

## Decisions

1. **Corpus.** `cargo xtask gen-corpus --size S|M|L --seed N --out DIR` writes a project folder
   with a workspace. Same size and seed give byte-identical trees: a splitmix64 stream, our own
   word list, a fixed workspace id and creation date, no clock or environment. Sizes are our
   reversible default, the spec does not define them: S = 100 pages; M = 10,000 pages plus one
   database of 10,000 rows (the ENF-04 workspace); L = 10,000 pages plus a 100,000-row database.
   `--pages N --rows N` override the counts (used by tests to run a small M shape). L is never
   generated in CI. The tool refuses a folder that already holds a workspace.
2. **Metric: deterministic work counters, not time.** Wall-clock on shared runners is too noisy
   for a 15 % gate, instructions counters are not portable without new dependencies, and the
   workspace forbids `unsafe` (no counting allocator). `cargo xtask bench` runs on corpus S: a
   Markdown parse + block edit + write-back of every page (`md.*`: pages, blocks, bytes in/out),
   workspace open + `workspace.info` counts (`store.counted_items`), and a journaled 50-file
   commit (`store.commit_ops`, `store.commit_bytes`). The counters are integers identical on every
   OS (generated files use LF only), so no per-OS tolerance is needed. Times are printed as
   information only.
3. **Gate.** `bench --check` fails when a counter exceeds `xtask/bench-baseline.json` by more than
   15 % (strictly), when a baseline counter is no longer measured, or when a counter is not in
   the baseline. `bench --update` rewrites the baseline (review the diff). `--baseline PATH`
   selects another file (tests).
4. **Test hook.** The environment variable `XTASK_BENCH_REGRESS_PERCENT=N` makes the Markdown
   round trip process N % more pages; acceptance tests use it to show a 20 % regression fails and
   10 % passes. It is read only by `bench`.
5. **In `xtask ci`.** `bench --check` is a step of `ci` (it runs in well under a second on S).
   `.github/workflows/` is untouched (rule 17): CI runs `cargo xtask ci`, so it picks the step up.

## Limits

The counters measure the work the benchmark drives (and the sizes the code under test produces),
not the speed of an implementation: a slower algorithm with the same counters passes. They catch
more work per operation (extra parses, bigger output, extra files) and corpus or format drift.
Real timings against ENF-04 are confirmed in L2 with the same corpus (M, L), on a reference
laptop, outside the gate.

## Amendment 2026-12-02 (D-48, spec gate-1.7)

- **Sizes now come from the spec** (decision 1 and its "our own default" are superseded): S = 1,000
  pages + one database of 10,000 rows x 12 properties (used for every merge); M = 10,000 pages
  (log-normal sizes, median 2 KiB, tail up to 1 MiB, nested, about 5 links per page) + one
  database of 100,000 rows x 12 properties; L = 50,000 pages + 500,000 rows (load and never-crash
  only, no time budget). Each size starts with pathological pages (empty file, 1 MiB page, deep
  nesting, a very long line, odd Unicode, CRLF, whitespace only). Word lists and templates are
  our own work (rule 24). Sizes are drawn with integer arithmetic only, so bytes do not depend on
  the OS's libm.
- **Sinks.** The generator streams through a sink: the disk sink writes the workspace, the hash
  sink only tallies file count, bytes and an order-free digest (`gen-corpus --hash`). AT-L0-12-a
  generates M twice through the hash sink instead of writing 110,000 files twice; one small test
  checks that the disk sink writes what the hasher hashes.
- **Gate.** `bench --check` still gates the deterministic counters at 15 %, now on S (about 2.6 s
  with the 11,000-file corpus written to disk, informational).
- **Later.** An instruction-count gate (iai-callgrind or equivalent, Linux only, corpus S, fail
  above 10 %) is required once real hot code lands, at the latest with AT-L1-10-e. The work
  counters stay as the portable gate.

## Amendment 2026-12-23 (US-L1-10, AT-L1-10-e)

- **Hot paths.** Text folding (`fold.*`), Markdown parsing (`md.*`) and the search query
  (`search.*`) are gated at 10 % instead of 15 %.
- **Instruction counts.** On Linux with valgrind, `bench` runs the xtask binary again under
  callgrind, collecting only inside one probe function (`instr.fold`, `instr.md_parse`,
  `instr.search_query`, on 120 small pages of the generator), and gates them at 10 %. No new crate.
  Elsewhere `bench` says they were not measured and `--update` keeps the committed values.
- **Limit.** The CI image is not known to have valgrind and this story does not change the
  workflow (rule 17), so in CI only the work counters gate until a workflow PR installs it. The
  committed counts depend on the toolchain and the C library; a toolchain move may need `--update`.
- **Test hook.** `XTASK_BENCH_REGRESS_PERCENT` also adds pages to folding, pages and query rounds to
  the search counters, and whole probe rounds (from 20 %) to the instruction counts.
- **Timing.** `bench --search` indexes 10,000 pages and times searches on them (ENF-04, AT-L1-10-d),
  for information: no test or gate holds a time. It holds on a built index only; the build time it
  prints comes on top for a search that has to build the index.

