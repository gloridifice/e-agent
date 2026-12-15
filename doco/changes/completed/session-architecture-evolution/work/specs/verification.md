# Cross-client evidence and bounded diagnostics

## Scope and current contracts

Target for deterministic conformance runs, phase-level diagnostics and the package-boundary decision. Extend the existing [performance method](../../../../../guides/performance.md) and [validation policy](../../../../../guides/testing.md). No telemetry service, permanent event log, timing-based CI threshold or replacement for native acceptance.

## Requirements

- Run versioned, synthetic input traces against both production client integrations. Compare ordered semantic observations against independent expected facts, not just against each other. Distinguish protocol guarantees from intentionally different UI actions, page sizes and rendering. Preserve a process-level service check for real framing, backpressure and worker dispatch counts.
- Diagnostics are local and opt-in. Measure connect/handshake, attach, storage read, worker readiness, queue wait, dispatch, admission, first visible content, handoff stages, projection, layout, frame submission and task offer/receipt separately where observed. Missing observations are unavailable, never inferred successes or zero durations.
- Use bounded counters and phase durations. Correlate by opaque run-local handles scoped to the appropriate conversation, connection, binding, request, submission, operation or task. Never use identifiers as unbounded metric labels. No prompts, text deltas, file paths, tool arguments, outputs, audio, raw errors, tokens or user configuration enter traces.
- Compare the same fixtures, work, build profile, machine and instrumentation state. Do not claim faster delivery by dropping data, changing limits or measuring queue insertion instead of presentation. A package split requires a separate decision grounded in dependency and build evidence.

## Boundaries, errors and compatibility

The normal path must not poll, block on a trace sink or retain a per-event history. Instrumentation loss affects only diagnostics. Compare intervals on one monotonic clock; link process-local results by scenario and causal identity, not by subtracting timestamps from unrelated clocks. Keep the existing desktop and terminal profilers usable independently.

## Acceptance scenarios

### V1. Conformance

Run the [client cases](session-client.md#acceptance-scenarios) with scripted transport and both real integration reducers, then a controller and observer against an isolated service. Compare a known expected sequence including unknown delivery and final dispatch count. A deliberate trace mutation such as an update gap must fail the corresponding expectation in both clients. Never record a real user's traffic as the fixture.

### V2. Diagnostic isolation

Run a synthetic prompt, tool, failed handoff and child callback with unique sentinel strings, first disabled, then enabled, then with a saturated sink. Verify unchanged user-visible results and dispatch count, no sentinel or raw payload in output, bounded storage and visible dropped-sample counts. Closing a session releases correlation state.

### V3. Comparable workloads

Record baseline and candidate results for cold attach, retained and expired reconnect, scrollback during streaming, tool completion and repeated tab changes. Count resets, materialized items, invalidated rows, cache reuse and frames. Verify content and [incremental work](transcript-updates.md#t3-patch-recovery-and-cost) before interpreting timing. Report missing platforms or unsupported counters explicitly.

### V4. Package decision

Compare production dependency paths, clean and incremental builds, packaging obligations and remaining API leakage for the client and storage boundaries separately. Confirm that normal desktop use needs no native backend calls and that `e-frontend` has no runtime dependency. Record a keep-or-propose decision with costs and evidence; absence of evidence means keep the module. Do not change package topology to satisfy this scenario.

## Current-document impact

Update the performance guide for delivered workloads and metric definitions. Update testing guidance only for durable new verification entry points. Keep raw runs local and record results with the executing change rather than in current contracts.
