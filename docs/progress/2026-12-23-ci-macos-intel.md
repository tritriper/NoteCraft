# 2026-12-23 — CI: macOS leg on Intel

The macOS leg of the gate runs on `macos-15-intel` instead of `macos-latest`: GitHub is short of arm64 Macs and every `macos-latest` job since 23/12 got no runner (cancelled after 15 min, no step run). Go back to arm64 when it recovers, and run arm64 before a release to `main` (ADR 0001 item 14).
