# Independent stage 4: A20 matched Windows release comparison

**Scoped evidence, not full A20 acceptance.** Compared locked, optimized Windows x64 `e` and `e-server` from clean `fcbf4ae39675f0b8dc8582a8e8b390590cc06f3a` and `0956a2e7f51c3ead8ca68b62e447102543842f1f`. The baseline worktree and prior evidence were left intact. Both builds used the same GPUI pin, toolchain, flags and host (Windows build 26300, i9-13900HX with 32 logical CPUs, 31.7 GiB RAM). The local root is `D:/MyProjects/Rust/e-agent-tui_worktrees/waf-stage4-0956a2e7/`. See `release-{base,candidate}.log`, `release-binary-hashes.txt`, `benchmark-host.log`, `a20.log` and `a20-matched.json`.

## First matched pair

The fresh-process workload used installed Pi 1.10.0 and the same synthetic local endpoint, disposable profile and 120×36 ConPTY on both builds. Each sample rendered two 122-chunk streams with a requested 12 ms interval, a short follow-up and 80 additional turns with fixed content. It then detached the terminal, waited for a normal service exit and read the saved history. Both produced exactly 83 ordinary endpoint requests and 75,039 saved bytes, with every expected historical answer marker present once in order. Cumulative native input in the last turn was 33,701 vs. 33,706 bytes. Full ANSI, viewport frames, endpoint event clocks, session phase JSON and identity-based process samples are in `terminal/perf-1-{base,candidate}/`. Optional title traffic is logged separately. No paid inference.

| Measurement | Baseline | Candidate |
| --- | ---: | ---: |
| Service lock ready (ms) | 1,388.6 | 1,249.0 |
| Terminal spawn to first frame (ms) | 1,506.1 | 1,498.3 |
| First send to loopback request (ms) | 575.3 | 662.9 |
| Request to first endpoint write (ms) | 0.5 | 0.3 |
| Endpoint first to last write (ms) | 1,942.4 | 1,913.5 |
| First endpoint write to first visible marker (ms) | 159.6 | 174.0 |
| Last endpoint write to last visible marker (ms) | 1,838.4 | 1,884.7 |
| Last send to loopback request (ms) | 108.4 | 26.0 |
| Saved history read (ms) | 39.1 | 36.7 |
| Peak sampled process-tree working set (MiB) | 314.4 | 303.3 |
| Combined sampled app CPU in 2.0 s settled idle (s) | 0.016 | 0.031 |
| Service normal exit after terminal exit (ms) | 2,836.6 | 2,073.1 |
| Sampled owned processes remaining at service exit | 0 | 0 |

There were no competing build or QA processes in either preflight. Total host CPU was 14.1% and 10.4%; the user's installed Preview remained untouched and sampled 3.1% and 4.7% of one logical CPU before these runs. Four other planned samples were **not started**: the same preflight caught installed Preview at 6.2–14.1%, above this probe's 5% quiet threshold. Keep these failures under `terminal/perf-{2,3}-*/events.jsonl`. The initial comparison therefore has one successful pair, not three pairs or a controlled noise distribution. Do not infer a dispatcher regression or acceptance from its 87.6 ms first-send difference; that interval includes native launch and the endpoint is separately timed. Working set is a sum of sampled processes, not system memory or proof that every short-lived child was sampled. Reveal timing includes frontend pacing and polling; this is not hardware display latency. OS page cache was not reset. The [Desktop handoff and cleanup runs](stage-4-desktop.md#additional-handoff-cleanup-and-pointer-evidence) are correctness checks on the candidate acceptance build, not matched Release timings.
