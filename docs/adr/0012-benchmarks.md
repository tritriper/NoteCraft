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
