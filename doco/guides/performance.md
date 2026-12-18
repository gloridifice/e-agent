# Performance measurement methodology

> Status: Current
> Authority: Repeatable profiling and benchmark method, not a store of historical measurements.

Use these workflows to locate startup, reducer, layout, scheduler, and terminal-frame regressions. Normal builds and runs must not retain unbounded samples or emit per-frame diagnostics.

## Build and runtime modes

Build with Tracy support only when a GUI trace is needed:

```powershell
cargo build --release --features tracy
$env:EAGENT_TRACY='1'; .\target\release\e.exe --agent dsh
```

The profiling binary remains effectively inactive unless profiling is enabled at runtime. Startup-stage timing and aggregate frame timing can be enabled independently without a Tracy GUI:

```powershell
$env:EAGENT_TIMING='1'; e --agent dsh
$env:EAGENT_FRAME_TIMING='1'; e --agent dsh
```

`EAGENT_DISABLE_SYNC_OUTPUT=1` is a compatibility diagnostic for comparing the normal synchronized terminal transaction with unsynchronized output; it is not a performance mode.

## Local session diagnostics

Set `EAGENT_SESSION_DIAGNOSTICS` to an existing absolute directory writable by the current user, then start a fresh client and service. On normal exit, each enabled process writes a new `session-<pid>.json` file. Unset the variable to disable diagnostics; this is independent of terminal timing and Tracy. Use a disposable directory and synthetic sessions. An abandoned or killed process may leave no report.

The report contains finite phase names, counts, summed and maximum nanoseconds on one monotonic clock, and outcomes (`observed`, `failed`, `abandoned`). Missing phase rows mean unavailable, not zero-duration success. At most 256 samples per process carry an opaque owner number and scope to link phases of one attachment, preparation, submission, callback or view. Owner numbers do not cross processes. Recorders never wait for the sample buffer: full and contended samples increment `samples_dropped`. Aggregates still include those observations. `owners_active` counts scopes still live at report time. No content, paths, provider identifiers, raw errors or configuration values are recorded.

Interpret these boundaries separately:

- Connect includes any local launch wait. Handshake is version negotiation; attachment ends only after the client validates the full initial or replacement preamble or the exact retained cursor. Storage read covers local query work, not waiting to enter the worker.
- Readiness starts when the launched worker enters preparation. Handoff has separate preparation/source revalidation, durable commit and source retirement intervals. Queue wait ends at the dispatch attempt, which includes the durable send fence and native enqueue. Admission ends only on matching evidence; cancellation or local handling does not establish admission.
- A task offer measures transfer to the result receiver or the native request queue. Receipt measures from offer to confirmed consumption or reconciliation. A worker or callback that goes away does not imply a receipt.
- Projection records terminal reduction and Desktop batch construction. Layout includes terminal pane geometry and Desktop scoped layout requests; invalidated Desktop list rows are requests to remeasure, not paint counts. Terminal cache counters distinguish rebuilds, patches, rendered rows and matching layout reuse. Terminal frame submission measures from the end of buffer rendering through synchronized output; First Content measures from a new assistant-text update to its next eligible tail frame submission. Neither is hardware display latency. GPUI compositor submission is not observed by this report.

For an isolation check, run the synthetic `codex_native` fixture with the `failed-handoff` argument and `pi_shared` with `receipts` (pass the argument after Cargo's `--`). Use the same private fixture roots and profiles in each run, with diagnostics disabled, enabled, and enabled with `EAGENT_SESSION_DIAGNOSTIC_SAMPLES=1`. The fixtures assert the dispatched inputs, tool outcome, failed candidate and consumed callback; check unchanged outcomes, no fixture strings in the report, zero active service owners after shutdown, and nonzero dropped samples at the smaller limit. The limit affects samples only, not the application workload.

## Repeatable workloads

Run release builds for timing comparisons:

```powershell
# Bridge attach and startup path
node tools/probe-startup.mjs

# Capture a real snapshot, then measure parse -> reduction -> first frame
node tools/dump-snapshot.mjs
cargo run --release --example timing_snapshot -- tools/cache/snapshot-sample.json

# Continuous streaming, scrolling, animation, Preview, and syntax work
cargo run --release --example timing_frames
cargo run --release --example timing_syntax
```

For session changes, pair the release `scrollback_stream_and_tool_workload_v1` on Desktop with `timing_frames` on terminal. Check order, exact answer, tool outcome and suffix count before comparing resets and materialized items. Run the `session_trace_v1` cases for cold attachment, retained reconnect and replacement, and the Desktop background snapshot and retirement case for focus changes. These fixtures do not measure display-server frame latency. Record unavailable counters rather than treating them as zero.

For a package-boundary decision, compare normal dependency graphs first. Use a fresh target directory for an equivalent locked build on each revision, then measure rebuilds after the same timestamp-only invalidations of the shared contract and storage database sources. Keep dependency sources warm, build profiles and feature selection identical, and report build contention separately from dependency changes.

Use the same terminal dimensions, build profile, input fixture, machine power state, and profiler attachment state when comparing runs. Record the commit, environment, command, fixture provenance, and relevant feature/environment switches with any published result.

### Desktop interaction workload (Windows)

Run `cargo test --locked --release -p e-desktop --bin e-desktop desktop_interaction_v1 -- --ignored --nocapture` in a separate process for each sample. This opt-in workload uses a 1200 × 800 GPUI test window with native text and bundled assets. It measures navigation hover on Appearance, cycling six Settings pages and scrolling through 2,000 restored items with wrapped read/edit groups. Check the hover, page, wrapping and scroll assertions before comparing results.

Each scenario and each switch destination reports nearest-rank P50 and P95 milliseconds after warmup. The first pair covers the whole operation. `input` includes dispatch, the TestApp update and any automatic redraws it triggers. `forced` measures the subsequent explicit draw and update. `renders` maps `(input renders, forced renders)` to sample counts, observed at an uncached parent of Desktop. A single operation can build several scenes. Compare matching render counts and the same workload version; do not sum percentiles or convert these timings to displayed FPS. The workload does not measure later animation frames, GPU presentation or service latency.

Alternate revisions on the same machine and compare paired process results over multiple rounds. Report spread; do not gate CI on timing.

## Interpretation

Separate the stages before optimizing:

- bridge attach and snapshot production;
- JSON parsing and event reduction;
- semantic materialization and layout/cache work;
- visible-row rendering;
- terminal draw and flush;
- scheduler delay.

A faster wall-clock result is not acceptable if it comes from stale output, omitted work, full-cache recomputation hidden by a smaller fixture, or weakened rendering/copy semantics. Pair timing observations with workload counters and UI/cache regression tests. Ordinary CI should assert deterministic workload and cache behavior rather than volatile local timing.

## Tracy use

Start the Tracy GUI before launching the profiling build, then inspect startup, main-loop, inbound-batch, transcript-layout, and terminal-transaction regions. Zone names must be string literals and should wrap meaningful work rather than individual trivial operations.

## Recording results

Keep measurements only when they support a current decision, in the owning Doco document and with the provenance described above. Delete obsolete reports rather than maintaining history or archive directories; Git preserves prior versions. Do not update architecture or this methodology merely because implementation performance changed. Update this document when the workload, metric definition, comparison discipline, or profiling procedure changes.
