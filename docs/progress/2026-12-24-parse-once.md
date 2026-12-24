# 2026-12-24 — A page is parsed once

Since US-L1-05 `Document::parse` gave the whole page to the parser twice, the first time only to know whether it starts with front matter: 160.9 million instructions on the probe instead of 105.2. The front matter is now found by the parser's own rule, written out and compared with the parser on 300,000 short texts. The count is 105.6 million; the baseline (95.8, from before lists and containers) is updated to it.

The regression went unseen because the CI runners have no valgrind, so their instruction gate does not run; that is a workflow change of its own.
