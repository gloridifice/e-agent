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

## Two additional matched pairs

Retried two pairs in a new root, `terminal-repeat/`, with the same binary hashes, workload and 5%-of-one-core installed Preview limit. The observer waited up to 35 seconds per sample for a quiet preflight instead of lowering the threshold. The original refusals remain in place. Order: candidate/base for pair 2, base/candidate for pair 3. All four additional runs passed; each again produced 83 ordinary requests, one of each saved answer in order and 75,039 saved bytes. All closed normally with no sampled children remaining. The preflight measured 1.6–4.7% installed Preview CPU and no other QA/build processes. Whole-host utilization still varied between 6.7% and 20.1%; the Windows user session was not stopped or changed. These are locally quiet-start measurements, not a reserved machine. The first pair remains separately auditable; no earlier debug data enters this comparison.

| Measurement (ms unless stated) | Baseline, pairs 2 / 3 | Candidate, pairs 2 / 3 |
| --- | --- | --- |
| Service lock ready | 59.2 / 30.8 | 46.7 / 47.2 |
| Terminal spawn to first frame | 154.6 / 242.0 | 169.4 / 145.7 |
| First send to loopback request | 703.9 / 671.8 | 636.7 / 644.9 |
| Request to first endpoint write | 85.6 / 68.2 | 9.5 / 0.3 |
| Endpoint first to last write | 1,889.0 / 1,854.6 | 1,903.6 / 1,979.9 |
| First endpoint write to first visible marker | 142.2 / 202.1 | 179.9 / 165.2 |
| Last endpoint write to last visible marker | 1,970.2 / 1,941.8 | 1,899.4 / 1,860.1 |
| Last send to loopback request | 24.4 / 20.0 | 40.5 / 34.0 |
| Saved history read | 27.5 / 27.8 | 27.2 / 27.6 |
| Peak sampled tree working set (MiB) | 320.5 / 300.6 | 300.6 / 300.3 |
| Sampled app CPU per ~2 s settled idle (s) | 0.016 / 0.016 | 0.016 / 0.000 |
| Service exit after terminal end | 2,749.3 / 2,766.0 | 2,073.4 / 2,066.2 |

`a20-repeat-matched.json` retains the additional sample results. `a20-phases.jsonl` shows 83 service dispatch/admission observations per sample, zero dropped service samples and zero active owners on normal exit. Service readiness was 510.6 / 562.4 / 536.6 ms on baseline and 593.8 / 567.7 / 579.7 ms on candidate; it includes installed Pi startup/handshake, not pure framework work. The first-send wall delta reversed direction in both repeats, and endpoint/host variation was material. The last-send delta also changed direction between pairs. Neither justifies attributing a regression to dispatch from this sample. The shorter service exit interval and lower sampled peak did survive all three pairs, within this workload only. No release Desktop renderer, longer growth stress, all-adapter process lifecycle or controlled host-noise envelope was measured.

## Release handoff timing and evidence limits

`release-handoff-verified/` captured three matched Pi→Codex first legs from one real ConPTY tab across the same Release binary pairs. The installed Codex loopback received one `offline/gpt-5.5` request per case with the exact prior Pi marker and recall instruction, responded within 0.4 ms of request parsing, and the next unique answer rendered in the same chat. Samples in pair order:

| Pi → Codex interval (ms) | Baseline | Candidate |
| --- | --- | --- |
| Submit to destination endpoint | 1,277.6 / 1,208.5 / 1,091.9 | 449.7 / 455.6 / 438.0 |
| Submit to visible destination answer | 1,522.5 / 1,328.2 / 1,339.1 | 585.1 / 584.7 / 576.8 |
| Service handoff preparation | 223.5 / 204.6 / 196.6 | 191.2 / 191.1 / 184.7 |
| Service handoff retirement | 797.6 / 754.4 / 641.6 | 14.9 / 15.1 / 15.7 |

Each service closed normally and no tracked identity remained. The retirement metric is a recorded service phase, not independent proof of the lifetime of each OS child. These are serial matching first legs, not six successful round trips: the driver reached Pi's catalog after Codex but was focused on the wrong provider and did not send the return turn. The preceding two evidence-local navigation attempts stopped before any Codex handoff; their logs and failure frames remain in `release-handoff/` and `release-handoff-focused/`. None of those incomplete attempts is a product handoff regression. The stock offline Desktop also supplies correctness coverage for both directions.

The corrected provider-column navigation produced **six successful complete round trips** in `release-handoff-roundtrip/`, three per build. The final viewport in each contained the exact Pi→Codex and Codex→Pi notices, the original turn, the new Codex answer and the return Pi answer in the same conversation. `a20-handoff.jsonl` retains the phase measurements; `a20-handoff-verification.log` records the viewport checks. Each service and TUI exited normally, with no active service owners or sampled process identities remaining. The six runs tracked 21 / 17 distinct identities per baseline / candidate run, respectively; the different process counts are observations, not proof that every transient process was captured.

| Round-trip interval (ms) | Baseline, pairs 1 / 2 / 3 | Candidate, pairs 1 / 2 / 3 |
| --- | --- | --- |
| Pi → Codex submit to destination endpoint | 1,203.6 / 1,166.4 / 1,169.3 | 450.0 / 564.6 / 449.8 |
| Pi → Codex submit to visible answer | 1,408.2 / 1,416.1 / 1,297.6 | 575.5 / 739.6 / 579.8 |
| Pi → Codex retirement phase | 729.0 / 704.7 / 737.0 | 14.9 / 15.5 / 14.2 |
| Codex → Pi submit to visible answer | 793.9 / 816.0 / 792.7 | 868.4 / 856.7 / 843.8 |
| Codex → Pi preparation phase | 518.9 / 537.6 / 510.8 | 568.5 / 556.9 / 553.3 |

The return leg includes native launch and renderer wait; it did not have a separately timestamped Pi endpoint request. The candidate was 40.7–74.6 ms slower to a visible Pi return in these three pairs; service preparation was 19.3–49.6 ms longer. Keep that difference open for a repeat with a Pi endpoint clock and tighter host controls. These serial handoff runs had no other Stage 4 builds or probes running, but did not have the stream probe's CPU preflight. They establish correctness for this installed two-route loopback, not for the full lifecycle matrix.

## Component fixtures (candidate only)

The optimized `timing_frames` example emitted real terminal ANSI to memory for a 1,002-message transcript and 120 scrolling/streaming frames at each size. Frame p50/p95: 0.73/1.31 ms at 80×40, 1.60/2.13 ms at 160×50 and 2.74/3.49 ms at 240×70. Each reported one cache rebuild, 119 cache patches and 119 layout reuses (`frame-fixture.log`). The current `scrollback_stream_and_tool_workload_v1` deterministic fixture matched the earlier counter baseline: one reset, 55 materializations and 12 suffixes (`scrollback.log`). The scoped `session_trace_v1` attach fixture passed in 0.03 s (`attach-fixture.log`; test execution, not cold attach latency). These candidate-only fixtures do not supply matched frontend latency or actual Desktop rendering evidence.
