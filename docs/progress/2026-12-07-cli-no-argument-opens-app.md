# 2026-12-07 — `notecraft` with no argument opens the window

`notecraft` alone now opens the desktop window, as `notecraft app` does (commands.md §9.1, owner decision
of 2026-12-07). It was a usage error (exit 2) until then. ADR 0013 #1 and ADR 0009 #11 updated; the two
CLI tests that pinned the old usage error drop that one case, and the parser test now checks that no
argument parses like `app`.
