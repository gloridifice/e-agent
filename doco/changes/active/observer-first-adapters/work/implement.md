# Implementation design

## 1. Baseline and goals
The [target contract](specs/adapter-observation.md) governs this work. Baseline: `537ab451`, no relevant uncommitted source changes at planning time. Recheck the checkout before execution.

- All six shared routes launch native stdio workers. [RuntimeHandle](../../../../../crates/e-runtime/src/lifecycle.rs) signals shutdown on drop. [Driver::run](../../../../../crates/e-agent-adapter/src/dispatch/driver.rs) joins the reader, writer and publisher and runs cleanup even after observer failure. Process ownership is explicit in [OwnedProcess](../../../../../crates/e-agent-adapter/src/process.rs) and [Codex Process](../../../../../crates/adapters/e-adapter-codex/src/process.rs). Removing their drop guards would leak trees without making pipes recoverable.
- [Context::change](../../../../../crates/e-agent-adapter/src/dispatch/ledger.rs) discards unpublished output and fences the gate on error. It does not undo prior protocol mutations. [Receipt reduction](../../../../../crates/e-agent-adapter/src/dispatch/budget.rs) already sheds some display data. Pi has bounded notices and Codex has scoped negative reverse replies. Extend these behaviors rather than treating every unknown as a fatal protocol error.
- [Actor::retire](../../../../../crates/e-server/src/shared_session/actor.rs) stops the worker and managed jobs. [LiveTranscript](../../../../../crates/e-server/src/live_transcript.rs) latches a write failure, skips later observations and blocks new input. [Eligibility](../../../../../crates/e-server/src/shared_session/actor/eligibility.rs) requires correlated settlement. Suppressing errors without repairing these paths strands the queue.

## 2. Overall approach
Keep the existing crate graph. Split lifetimes inside `e-server`, not across a new IPC boundary.

```text
native CLI <-> binding transport owner <-> adapter protocol state and operation ledger
                                                      |
                                    replaceable observer / ordered publication
                                                      |
                                  session actor -> storage and client projections
```

- `e-agent-adapter` runs one supervisor per binding. The supervisor, not a subscription, owns the cleanup future, process guard, sole framed reader, serialized writer, stderr drain, stop path and last committed protocol state. Preserve startup leftovers and the same pipes at the live handoff. No second reader, writer or session initialization during repair.
- `e-agent-acp` and each `e-adapter-*` own direction, wire identity, native semantics, summaries, safe refusals and any verified read-only probe. The SDK owns bounded framing utilities, ordered publication and recovery orchestration. No provider switch table in the actor.
- `e-agent-kernel` decides which scoped action may proceed, when a recovery attempt is due and when observed evidence suffices. It uses caller-supplied monotonic time, not tasks, IPC, storage or provider calls. `e-runtime` owns neutral types and handles.
- `e-server` retains the lease, scheduler, permissions, pending decisions, MCP/Pi bridge, task coordinator and durable delivery. It replaces an observer without ending a binding. Clients render state; a frontend reconnect neither starts nor spends native retries.

## 3. APIs and data model
Proposed internal interfaces, not existing APIs. Names may change; keep the separation of authority.

| Owner | Proposed interface | Meaning |
| --- | --- | --- |
| SDK / codec | `next_record(&mut self) -> Record<T>` | `Frame(T)`, `Gap(reason)` or `End(transport_evidence)`. A gap has no raw payload. |
| Adapter | `classify(&frame) -> Disposition` | Exact handling, display only, omit, scoped negative reply or reconcile a specific fact. Only a protocol owner may encode a response or qualify a probe. |
| Runtime | `RuntimeHandle::observe(&self, cursor: Option<Cursor>) -> Result<Observation, AttachError>` | Single active consumer per binding. Return a contiguous suffix or a normalized checkpoint plus subsequent batches. Dropping `Observation` detaches only that consumer. Keep the owning handle until explicit retirement and join. |
| Runtime | `Observation::ack(&mut self, sequence: u64) -> Result<(), Stale>` | Advance only after the complete batch is applied. Cursor identifies binding, observer generation and committed sequence. Reject stale acknowledgements. |
| Kernel | `Recovery::advance(&mut self, event: RecoveryEvent, now: Instant) -> RecoveryAction` | Per binding: repair locally, schedule a deadline, probe, publish restored, await evidence, finish exit or request scoped stop. Match every completion to binding, episode and attempt. |
| Service | `apply_observation(&mut self, binding: Binding, update: ObservationUpdate)` | Project health independently of `AgentStatus`, `RecoveryState` and persisted delivery. No health variant grants control or completes a turn. |

Preserve true owner-drop cleanup and platform verification. A detached consumer must not drop the owner. Use a separate, bounded latest-health signal so an overflowing display queue cannot hide loss or stop. Keep raw frames, native IDs and correlation maps binding-private. Maintain in-memory checkpoints only; no new database, protocol service or replay of native writes.

## 4. Algorithms and rules
### Ingress and contention

1. For live JSONL and startup, retain a partial record across reads. On overflow consume through LF in fixed-size slices, report one gap and parse the following bytes normally, including bytes already in that read. Reject malformed records individually. Treat a trailing partial record and actual EOF separately. Do not change offline imports or client transport validation.
2. Determine direction and correlate exact binding, session, operation, run, request and decision before applying effects. Unknown fields do not discard recognized semantics. Route extras before strict reducers, including during `Preparation::observe`. Buffer only bounded early facts; retain workspace, trust, route, attachment, snapshot and readiness checks. Never use a generic notice as evidence. Isolate ambiguous replies and handle reverse calls as specified in [default handling](specs/adapter-observation.md#default-to-continued-execution).
3. Validate transitions before committing. Stage affected domain updates and facts together, then publish one ordered batch. An error after partial mutation invalidates that scope: restore its last committed state or quarantine it for reconciliation. Never continue with partially mutated or poisoned state. Keep irreversible write commitments outside rollback. Do not turn `Err` into unconditional `Ok` or route ordinary errors to `gate.fence()`.
4. Bound bytes and counts at ingress, publication and replay. Reserve space for stop, decisions, write disposition and terminal facts independently of optional data. Shed previews and reasoning, coalesce notices and progress, and split display text safely before assigning batch sequences. Retain one authoritative final and usage charge. If exact evidence cannot fit, mark the affected fact missing outside the full queue. Do not invent a terminal record. Keep draining, refuse an identifiable unserviceable request safely, and restrict only dependent actions. Compact old correlation IDs only when late replies cannot alias live IDs. No lock spans IO, a queue wait or an external effect.

### Observer repair and delivery

- Separate observer gaps, scoped operation failures, proven link loss, verified exit and cleanup uncertainty. A generic runtime error cannot authorize teardown. Preserve one writer and the independent stop lane even when publication fails. A partial write is possibly delivered: never append another frame to a damaged write stream. Keep a usable read direction and use the owned stop handle when protocol interruption is unavailable.
- Republish only committed observations. Keep a bounded suffix keyed by binding and sequence; at a gap capture the committed watermark, current run, pending attempts and decisions, relevant terminal facts and explicit omissions in one serialized step. Fence the old observer, then apply only newer batches. Restore state, not command handlers. On repeated failure at the same watermark, suppress the offending display item or isolate the damaged scope; wait for new evidence or explicit recovery rather than spinning.
- Keep the supervisor and its binding-specific bridges alive if a replaceable observer task fails. In minimum mode, continue draining, process identifiable control traffic and surface one compatibility warning even when no content can be rendered. Resume precise handling per event, without waiting for every gap to close.
- Split live correlation from history persistence in `LiveTranscript`. Do not advance the applied cursor before reducing a complete batch. Record durable effects by existing delivery and record identity; after an ambiguous write, check the leased store before retrying any local persistence. Never reapply an admission, answer, tool action or callback during projection rebuild. If a write cannot be reconciled, retain uncertainty and expose the gap. A failed optional write must not block later input. A failed mandatory pre-dispatch fence means **unsent**: retain the input and resume only after the fence succeeds. Never advance coverage, seal a continuation or claim a complete history across missing facts.
- Reconcile on new correlated evidence or one supported read-only query per unresolved revision, not a polling loop. A local snapshot such as Codex `LocalSnapshot<Ping>` is not a native liveness probe. Match both start and end evidence to their owner. Remove stale display holds when the original foreground demonstrably ended. An authoritative end without a known result does not certify admission, success, cleanup, route selection or callback consumption. If delivery remains ambiguous, pause automatic work and offer existing explicit recovery when no live conflict remains. A held review still needs a valid decision or authoritative withdrawal.

### Link loss and stop

- Only the transport owner can report hard loss, such as closed pipes or a confirmed disconnect. Check process exit and drain accepted frames first. Keep partial-direction failures scoped while observation is usable. Remove ordinary turn and native retry kill timers from kernel timing and adapter hooks, not startup, control, cancellation or cleanup budgets.
- Run the [three-attempt schedule](specs/adapter-observation.md#recover-the-original-link) from one deadline at a time. Use the binding's bounded control budget for each active attempt. Recheck the live owner, resubscribe where possible, and request an adapter-qualified read-only attachment or state confirmation. Without such a facility, recheck for original-link recovery or exit at each deadline and report unavailable if still broken. Never create another process to simulate an attempt. A saved Pi file or Codex thread resume is not a live attachment. No support is presumed for any CLI.
- Require matching session and current work, or a qualified terminal transition. Do not count the same loss twice. Cancel timers and ignore stale completions on recovery, explicit stop, exit or retirement. Immediately before the final stop, serialize a last ownership and loss check against incoming evidence. Invoke only the affected process guard, never a cached PID or conversation-wide `ForceEnd`. Keep the original outcome separate from verified cleanup and preserve the existing controller-only fresh-send exception after retirement.
- Separate failed-parent retirement from `stop_tasks()`. Preserve independently owned child workers, pending child reviews and result records. Observation recovery never transfers a callback attempt, receipt or grant to a replacement binding. The separate doco:conversation-callback-recovery change governs fresh claims for proven unsent ordinary result data after a user send or handoff; this change alone does not enable them. A native descendant inside the terminated tree is not an independent worker: report its actual outcome or uncertainty. Keep established explicit Stop All and normal shutdown behavior.

### Client status and diagnostics

Publish a service-owned, bounded `SessionEvent::ExtensionStatus` under a new reserved key distinct from `RecoveryState::KEY`. Encode only health, attempt/limit, scoped reason and coalesced count, with a shared parser in `e-runtime`. Filter native attempts to spoof that key. Include current status in ordered local updates and replacement snapshots; clear it on repair or retirement. Unknown status text is display-only. Keep existing LAN privacy filtering. No new wire variant or version change.

Use existing Desktop and TUI notice/status surfaces. Show compatibility loss, the reconnect attempt (for example, “Reconnecting, 2 of 3”), recovery with any omissions, verified stop or cleanup unknown. Do not report model failure or a stopped process without proof. Coalesce by binding and reason. Log only bounded local metadata: backend and available CLI version, sanitized event category, stage, count, attempt and outcome. No raw arguments, stderr, credentials, review bodies or unknown payloads.

## 5. Fixed decisions and discretion
Fixed: one in-process owner per binding, positive evidence for privileged actions and settlement, default continuation for unknown events, scoped cleanup, no replay, the retry schedule and all six adapters. No independent daemon, permission change or cross-restart guarantee. Implementation may choose private names, buffer layout and localized wording within existing bounds. Backend reattachment requires native evidence; lack of support is an explicit capability limit, not a reason to simulate success. No blocking design questions.

## 6. Verification and documentation impact
Use [A1–A6](specs/adapter-observation.md#acceptance-scenarios) and the [qualification guide](../../../../guides/testing.md#runtime-qualification). Extend existing kernel timing, SDK dispatch, runtime exit, Pi dispatch and actor recovery cases. Split the Pi test that currently groups invalid JSON, EOF, mismatched replies and duplicate dialogs: retain the no-false-settlement and no-unauthorized-write assertions while distinguishing record rejection from transport loss. Check native write counts, identity and follow-up usability, not just task survival. Verify resource bounds and process-tree cleanup on Windows and Unix. Record native and deterministic evidence separately.

After delivery update the ownership map and affected contracts named in the [target spec](specs/adapter-observation.md#current-document-impact). No new ADR, README, storage migration or release target is required.
