# Implementation design

## Baseline and goals

Clean worktree at 620c397 with pinned yummy-gpui. Exclude main checkout edits. Desktop main.rs selects demo.rs (--mock/--fixture) or live.rs and live/transcript.rs. UI construction in ui.rs and ui/conversation.rs is not presentation. Switching an open tab retains its subscription. e-tui/src/profile.rs already gates tracy-client 0.18; do not depend on e-tui.

## Overall approach

Separate uninstrumented process sampling from diagnostic traces and correlate them by workload, not by assuming the profiler is free.

## APIs and data model

Add an optional matching client dependency and desktop-local helpers, keeping the enabled client alive for the process. Compile probes out by default. Use static synchronous zones for event batches, snapshot application, content parsing/highlighting, tab activation and view construction. Plot available workload counts (visible/total items, batches, cache work). Mark actual observed frame boundaries only; label render proxies separately. No forced frames, content strings, unbounded samples or guards across awaits. Correlate operations by numeric generation and monotonic timestamps through first feedback and matching content; invalidate superseded operations and report timeouts. Distinguish closed-session attach from warm activation. Only investigate allocation tracing separately if retention warrants it.

## Algorithms and rules

Under tools/desktop-perf use PowerShell orchestration and CSV/JSON analysis (Python standard library allowed). Generate deterministic fixture sessions of 20/200/2000/10000 items with text, Markdown, code and tools. Drive only owned windows, validate selected content, include controlled streaming and a separate temporary-state live run without credentials or real providers. Clean up owned processes on timeout. Keep raw data and traces ignored locally. Never install tools or change global tracing settings without permission.

Sample process CPU time deltas per elapsed second (100% = one core), working set and private bytes per PID. Capture PresentMon displayed intervals or equivalent validated ETW evidence separately from Tracy CLI capture/export. Use a common timebase or explicit synchronization for cross-source intervals. Reject failed actions and missing traces with diagnostics. Report counts, nearest-rank P50/P95/P99/max, FPS over active windows and fractions exceeding refresh budget, 33/50/100 ms. Do not count idle gaps as jank. Record build, revision, display/DPI, power, tooling, fixture, warmup and profiler state. Run three measured repetitions after warmup; flag noisy or incomplete runs.

## Fixed decisions and discretion

Keep the dual build and fixture/live separation. Tool adapter details and probe names are discretionary.

## Verification and documentation impact

Check both builds, runtime gating, actual trace export, workload correctness and raw-to-summary calculations. Compare instrumented and plain runs separately. Update doco/guides/performance.md for methodology only; no architecture or user interaction contract change. No optimization or timing thresholds in CI.
