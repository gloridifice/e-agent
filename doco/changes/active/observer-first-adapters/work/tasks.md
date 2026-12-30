# Execution tasks

- [x] 1.1 Separate observation health, native execution, delivery and stop authority in the runtime and kernel.
  - Design: [interfaces](implement.md#3-apis-and-data-model), [intervention rules](specs/adapter-observation.md#limit-intervention)
  - Acceptance: Deterministic transitions distinguish local damage, link loss, exit and cleanup. Silence and ordinary run/retry duration cannot authorize a stop. Explicit stop budgets remain independent. Cover [A3](specs/adapter-observation.md#a3--local-failure-and-repair) and [A5](specs/adapter-observation.md#a5--reconnect-and-exhaustion).

- [x] 2.1 Move process and pipe ownership out of the replaceable observer and implement bounded observation recovery.
  - Dependencies: 1.1
  - Design: [ownership](implement.md#2-overall-approach), [repair](implement.md#observer-repair-and-delivery)
  - Acceptance: Dropping or replacing an observer preserves the process, reader, writer and committed state. A stale cursor cannot duplicate an effect. Stop and real owner cleanup work with full queues. Verify [A2](specs/adapter-observation.md#a2--decisions-under-pressure) and [A3](specs/adapter-observation.md#a3--local-failure-and-repair).

- [x] 2.2 Isolate live framing, routing, reducer and publication faults in shared dispatch and ACP.
  - Dependencies: 2.1
  - Design: [ingress and contention](implement.md#ingress-and-contention)
  - Acceptance: A split oversized or malformed record cannot consume the next record. Unknown notifications, request handling, ambiguous responses and saturation follow [A1](specs/adapter-observation.md#a1--forward-compatibility) and [A2](specs/adapter-observation.md#a2--decisions-under-pressure) without unbounded retention or partial state commits.

- [ ] 3.1 Apply precise handling, generic fallback and qualified synchronization to Pi, Codex, Claude Code, Cursor, Antigravity and DSH.
  - Dependencies: 2.2
  - Design: [adapter contract](specs/adapter-observation.md#default-to-continued-execution)
  - Acceptance: Check startup, active and idle behavior on each route. Known features, native correlation, permissions and role-specific controls still work after unfamiliar events. Remove ordinary runtime and retry kill paths. Document which native probes are authoritative and which are unavailable. Exercise [A1](specs/adapter-observation.md#a1--forward-compatibility) through [A4](specs/adapter-observation.md#a4--missing-evidence).

- [ ] 3.2 Reconcile service state and persistence without retiring healthy bindings or replaying work.
  - Dependencies: 2.2
  - Design: [observer repair and delivery](implement.md#observer-repair-and-delivery)
  - Acceptance: Preparation, active batches, storage errors and late evidence distinguish missing display details from missing mandatory receipts. Restore the next safe send and retain unresolved delivery, decisions and queue identity per [A3](specs/adapter-observation.md#a3--local-failure-and-repair) and [A4](specs/adapter-observation.md#a4--missing-evidence).

- [ ] 4.1 Wire same-work recovery, three attempts, race handling and single-agent cleanup into all supported worker roles.
  - Dependencies: 3.1, 3.2
  - Design: [link loss and stop](implement.md#link-loss-and-stop)
  - Acceptance: Verify third-attempt success and exhaustion, unsupported physical reattachment, verified exit, Stop races and uncertain cleanup. Preserve healthy children, independent sessions and callback ownership under [A5](specs/adapter-observation.md#a5--reconnect-and-exhaustion) and [A6](specs/adapter-observation.md#a6--isolation-and-client-continuity).

- [ ] 5.1 Project bounded status, generic notices and private diagnostics for Desktop and TUI.
  - Dependencies: 4.1
  - Design: [client status and diagnostics](implement.md#client-status-and-diagnostics)
  - Acceptance: Both clients distinguish degraded observation, reconnect, restored, stopped and unverified cleanup across live updates and snapshots. Repeated errors coalesce, no sensitive fields leak and user controls work under [A2](specs/adapter-observation.md#a2--decisions-under-pressure) and [A6](specs/adapter-observation.md#a6--isolation-and-client-continuity).

- [ ] 6.1 Verify the integrated change and synchronize delivered current contracts.
  - Dependencies: 5.1
  - Design: [verification and documentation](implement.md#6-verification-and-documentation-impact)
  - Acceptance: Record [A1–A6](specs/adapter-observation.md#acceptance-scenarios) results with scoped Rust checks, deterministic stdio peers, isolated CLI and client workflows, including write counts, bounded resource use and platform cleanup. Distinguish blocked lanes from passes. Run workspace formatting and Clippy for the full Rust change. Review architecture, runtime, sessions, presentation and admission documents against delivered behavior; run `doco check observer-first-adapters`.

## Verification
- 1.1, 2.1: `cargo test --locked -p e-agent-adapter --test dispatch -p e-agent-kernel --test behavior --test operation_gate -p e-runtime --test worker_exit` passed on Windows (41 tests in the joint run). A2/A3: replaced readers, stale acknowledgements, damaged records, decision pressure, full queues, long prompts and retries, writer failure and independent Stop. A5: deterministic transport checks covered exact delays, wrong owner and work, third-attempt recovery, fresh episode exhaustion, stale replies, exit drain, cleanup failure and a surviving sibling. The exit test used a real Windows child; the successful reconnect used a controllable transport, not severed stdio.
- A1–A4: scoped framing and dispatch tests checked damaged lines, saturated consumers, retained reviews, Stop, stale observer acknowledgements and subsequent writes. A full journal previously lost the end of a released run. The pressure regression now requires the exact terminal fact, replay to the current observer only and one subsequent native write; draining without that end still cannot authorize input.
- 2.2: `cargo test --locked -p e-agent-adapter --lib jsonl` (2), `cargo test --locked -p e-agent-acp --test live -- --ignored` (1) and the 31 shared dispatch cases passed. The journal and decision tests check real writes under contention rather than inferring success from an empty queue.
- A1/A2/A4: `cargo test --locked -p e-adapter-codex --test dispatch_native` first failed when malformed completion data, 600 display IDs or hundreds of unfinished compactions masked later evidence. The repaired peer run retained approval decisions and the initial Steering echo under pressure, preserved native collaboration evidence, and delivered the final reply and the next turn on one initialization.
- A2/A4: a Windows Codex peer first reproduced automatic refusal after 4,096 distinct plan items and a quarantined foreground turn after a conflicting Steering echo. The repaired peer accepted an exact review after the flood, rejected a late decision on an ended item, and preserved the foreground review and turn end across conflicting echoes, summaries, replies and a Steering timeout. Uncertain Steering was not credited or replayed.
- A4: the queued Steering regression failed with a generic refusal before the writer distinguished a proven non-write. The Codex process fixture reproduced an ACK without an echo followed by a blocked ordinary send. `callback-delegation` and `shared-steering` then passed with uncertain delivery retained and the settled turn released. The DSH service fixture passed after surfacing the unconfirmed route on the waiting submission.
- A5–A6: `cargo test --locked -p e-runtime --lib session_client` (8) and `cargo test --locked -p e-server --lib shared_session::actor::` (29) passed in the initial integration. The replacement snapshot regression failed before allowing an independently owned child decision without a parent binding. A controllable link verified write counts across recovery, pause, exhaustion and Stop. It does not establish real reattachment on the six local stdio routes.
- A5/A6: an isolated ACP peer emitted malformed JSON, completed the first request, then closed stdout while remaining alive on the second request. Windows TUI showed attempts 1/3, 2/3 and 3/3 and verified stop after about 7.4 seconds. Hidden Desktop (1500 × 1000 at 125%) showed one compatibility warning, the two later attempts and confirmed stop separately from unconfirmed settlement. Both kept the draft and the same conversation. The wire trace contained exactly two inputs on the first PID and no replay. Pressing Enter after verified stop sent the retained draft once on a new process in the same tab. The TUI previously lost the final stop status on detach and incorrectly marked a failed delivery with a success check.
- A3/A4: on Windows the joint actor, transcript and delegation suite reproduced the loss of a confirmed Steering receipt when the parent exited during a SQLite write outage. The repair retained the original operation, saved it once after storage recovered and rejected a stale receipt after replacement. Both accepted-only and settled cases passed. Permanent storage failure cannot keep the service alive indefinitely or make unwritten evidence durable across shutdown.
- A5: `cargo test --locked -p e-agent-adapter --lib -- --ignored --nocapture dsh_cancellation_empties_job_with_live_stdio_mcp_helper` verified the installed Windows DSH launcher and a live stdio MCP helper. Both belonged to the job, both handles signalled exit, and the job's active process count fell from nine to zero while the duplicate job handle and stdin remained open.
- Windows Codex peer regressions: unrelated early completions no longer replace the matching terminal. The already implemented refusal isolation passed stalled and draining peer cases with exact review, Stop, and subsequent input.
- Deferred pressure cases (maintainer triage): Windows stress probes observed a Pi review timeout during a burst of 512 unsupported dialogs and an uncertain Claude operation with 4,096 serial extension requests. The Claude probe did not isolate the failure stage. These are extreme-load failures, not passes. No duplicate execution or unauthorized approval was observed. Track the pre-existing limits separately; do not relax decision ownership to raise throughput.
- Acceptance scope: the maintainer requested Windows verification only for this delivery. Unix process-tree execution is deferred, not a pass. The earlier `cargo check --offline --locked --target x86_64-unknown-linux-gnu -p e-runtime -p e-agent-adapter --tests` was compile-only.
