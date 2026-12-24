# 2026-12-24 — A faster hostile-parameter sweep

The sweep of every command with every hostile value took over 3 minutes on Linux and 17 on an Intel Mac, and grew with each command: pages created by one command stayed in the sample, and every later call opened and hashed them all. Each command now has a sample of its own, and the commands are shared out among a few threads. The cases are the same; the sweep takes about 10 seconds.
