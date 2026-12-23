# Execution tasks

Use the [implementation design](implement.md) and [target contract](specs/worker-dispatch.md). The scenario IDs below refer to the [acceptance matrix](specs/worker-dispatch.md#acceptance-scenarios). The migration order keeps existing eligibility checks in place until every worker can refuse safely.

**Resumed:** see the [handoff](handoff.md) for the stage 1 integration boundary and the [baseline](baseline.md) for caller ownership, workload and limitations. The change remains active.

**Scope:** target work, not a completion report. Use the [operation gate](implement.md#35-operation-gate) and [evidence requirements](specs/native-evidence.md), not current match arms or unexplained fixture expectations, as migration criteria. No parallel legacy and replacement dispatch for the same operation. Scenario references in section 1 mean type, gate and controlled-transport checks; section 2 covers the individual adapter boundary. Tasks 3.1–3.3 exercise the actor reducers with injected dispositions before removing preflights. Only 3.4 and 4.1 can certify integrated operation-first behavior.

## 1. Establish the boundary

- [x] 1.1 Inventory the command paths and protect the current baseline.
  - Design: [current entry points](implement.md#1-baseline-and-goals), [dispatch inventory](implement.md#32-dispatch-inventory)
  - Acceptance: Account for each `RuntimeCommand` and `AgentRequest` family, including wrappers, native replies and handoff cleanup. Identify service policy separately from implementation checks. Trace direct, shared, child and side callers, launcher restrictions, detached probes and server eligibility. Reproduce the [baseline risks](specs/native-evidence.md#reading-the-baseline) against contracts and isolate any discrepancies. Record existing failures and comparable resource measurements before changing code; do not absorb unrelated working-tree edits.

- [x] 1.2 Define correlated runtime dispositions and nonfatal refusal handling.
  - Dependencies: 1.1
  - Design: [start versus finish](implement.md#33-start-versus-finish), [identity rules](implement.md#34-identities-and-evidence)
  - Acceptance: Distinguish absent support, temporary non-write, definitive failure and unknown effect. Keep existing evidence payloads. A withdrawal attempt has a separate identity from its target. Errors for it cannot reject the parent input. Define the worker-issued run target, prompt target before run assignment, readiness revisions, scoped decision validation, dedicated stop submission and terminal failure path. Build every command producer and event consumer against the revised internal types, including the Pi runner and detached workers, without changing client IPC. Keep senders on a path actually serviced until [cutover](implement.md#46-safe-cutover). Check the envelope and reduction cases of [S06, S08, S11 and S12](specs/worker-dispatch.md#acceptance-scenarios); integrated checks follow migration.

- [x] 1.3 Implement validated immutable tables, binding-local context handles and asynchronous dispatch.
  - Dependencies: 1.2
  - Design: [behavior and context](implement.md#31-immutable-behavior-and-binding-local-state), [async workflow](implement.md#33-start-versus-finish)
  - Acceptance: Required handlers, explicit optional fields and exhaustive routing enforce the intended build checks. Validate dependent slots before native startup. Prove the same table works with two independent contexts. Keep locks private to synchronous context transitions within a binding. No guard across waits, cross-binding mutable state, server `FeatureSet`, support RPC, context downcast or per-call table construction. Check construction and isolation under [S01, S02 and S18](specs/worker-dispatch.md#acceptance-scenarios); check asynchronous execution with the gate and pump in 1.4–1.5.

- [x] 1.4 Implement the pure gate, binding ledger, per-domain hooks and supervised lease transfers.
  - Dependencies: 1.3
  - Design: [gate and ownership](implement.md#35-operation-gate), [input reduction](implement.md#36-input-reduction-and-control-progress)
  - Acceptance: Show exclusive admission, dependency-aware refusal, ordered native evidence, exactly one owner, checked multi-step writes and recovery after lease loss. Exercise [S15–S20 and S22](specs/worker-dispatch.md#acceptance-scenarios), including static and dynamic route ambiguity. Use existing kernel clocks and settlement rules.

- [x] 1.5 Implement independent stop admission, a serialized revocable writer, bounded publication and process supervision.
  - Dependencies: 1.4
  - Acceptance: Verify simultaneous saturation, early stop, stuck or partially written frames, receiver loss and panic. Test deadlines with a controlled clock, not sleeps. Verify [S09, S14, S16, S21 and S22](specs/worker-dispatch.md#acceptance-scenarios), including no idle polling and a cleanup result independent of the event sink.

## 2. Migrate native workers

- [ ] 2.1 Migrate Pi, including its companion and consumption evidence.
  - Dependencies: 1.5
  - Design: [P1–P3](specs/native-evidence.md#pi)
  - Acceptance: Immediate native steering still works. The context owns the pending ID, deadlines and withdrawal target. Preserve group scope confirmation, cancellation races, native deferral and independent interruption. Verify [S02, S07–S09 and S11](specs/worker-dispatch.md#acceptance-scenarios) without staging inserted messages until a tool boundary.

- [ ] 2.2 Migrate Codex and exercise steering without withdrawal.
  - Dependencies: 1.5
  - Design: [C1–C2](specs/native-evidence.md#codex)
  - Acceptance: Preserve turn, thread and user-item correlation in both acknowledgement orders. Missing withdrawal produces an action error only, not a failed steer. Check restricted bindings separately. Verify [S04, S06, S09 and S11](specs/worker-dispatch.md#acceptance-scenarios).

- [ ] 2.3 Migrate Claude Code and Cursor.
  - Dependencies: 1.5
  - Acceptance: Verify [L1–L3](specs/native-evidence.md#claude-code) and [U1–U2](specs/native-evidence.md#cursor), including version-qualified lifecycle, trust, route readback, interrupt before replay and unsupported requests under [S03, S13 and S19](specs/worker-dispatch.md#acceptance-scenarios).

- [ ] 2.4 Migrate Antigravity and DSH.
  - Dependencies: 1.5
  - Acceptance: Verify [A1–A2](specs/native-evidence.md#antigravity) and [D1–D2](specs/native-evidence.md#dsh). Distinguish tool liveness, cancellation receipts and platform cleanup. Verify the unavailable detached-only interrupt and DSH's teardown-dependent publication order under [protocol gates](implement.md#protocol-specific-gates-without-driver-branches). Include [S03, S10, S13 and S21](specs/worker-dispatch.md#acceptance-scenarios). No per-adapter missing-handler stubs.

## 3. Switch service policy to operation results

- [ ] 3.1 Integrate refusal settlement with the transcript and scheduler before enabling first attempts without preflight.
  - Dependencies: 2.1, 2.2, 2.3, 2.4
  - Design: [steering transitions](implement.md#42-steering-waiting-and-bounded-retries)
  - Acceptance: A proven non-write closes only its prepared attempt; later ordinary input uses a new attempt with the same submission. Count native writes and history records. Keep a real `Flight::Steer` addressable even if projected as `Dispatched`; don't confuse it with an ordinary first prompt. Check wake-up ordering, no repeated retries, early removal, replacement binding and uncertain writes under [S03–S05, S11 and S12](specs/worker-dispatch.md#acceptance-scenarios).

- [ ] 3.2 Move withdrawal scope and main stop to the operation-specific evidence path.
  - Dependencies: 3.1
  - Design: [withdrawal and interruption](implement.md#43-withdrawal-and-interruption)
  - Acceptance: Exact target and review ownership survive pending events. Stale approvals cannot affect newly queued items, even at equal counts. Stop never depends on approval or a successful withdrawal. Verify [S05–S10, S14, S21 and S23](specs/worker-dispatch.md#acceptance-scenarios), including stop followed by a fresh send.

- [ ] 3.3 Migrate service reducers for non-steering intents before deleting preflights.
  - Dependencies: 3.2
  - Design: [service obligations by intent](implement.md#45-other-operation-families)
  - Acceptance: Exercise [S13, S15, S17, S19 and S24](specs/worker-dispatch.md#acceptance-scenarios). Include [model readback under one lease](implement.md#worked-example-a-model-change-immediately-followed-by-input), [native controls and private reply](implement.md#native-controls-and-the-private-reply) including detached refusal and local compaction failure, temporary Record restoration, [keyed decisions and early stop](implement.md#review-and-interrupt-routing), MCP continuations, metadata jobs and handoff failures. Keep private results private and account for every hold on refusal.

- [ ] 3.4 Remove obsolete implementation gates and enable operation-first dispatch.
  - Dependencies: 3.3
  - Acceptance: No first-attempt support preflight, server implementation matrix, duplicated legacy route or two-command probe. Retain independent controller, native safety, queue, Record, handoff and recovery constraints. Review runtime capability consumers individually; preserve disclosures required by the client contract. Verify [S03–S14, S18, S23–S25](specs/worker-dispatch.md#acceptance-scenarios) end to end, including a real first attempt through each previously gated path. Record the adapter-local change surface separately from the framework migration; demonstrate opt-in and opt-out using an existing qualified implementation, not a new public capability.

## 4. Verify and synchronize

- [ ] 4.1 Run integrated validation and synchronize delivered contracts.
  - Dependencies: 3.4
  - Acceptance: Map actual evidence and explicit gaps to [S01–S25](specs/worker-dispatch.md#acceptance-scenarios). Use the scoped commands below, workspace formatting and Clippy, and isolated native checks where available. Recheck the affected [agent admission](../../../../specs/agent-admission.md) rows. Update architecture and runtime specs only for delivered behavior. Run `doco check worker-adapter-features`. Do not claim full acceptance from fixture-only coverage.

## Verification

**Status:** stage 1 verified at the shared type, gate and controlled transport boundary. No native adapter has switched to the new driver. Service implementation preflights, client IPC and persistence remain unchanged. No stage 2–4 acceptance is implied.

### Stage 1 verification (Windows, 2026-12-23)

- 1.1: [caller inventory and controlled comparison](baseline.md), including the original six peer harnesses, the failing P2 regression injection, repeat counts, working sets and timing variation. No installed CLI or live provider claim. Adapter-specific injections not covered by the original peers remain in section 2; matched isolated full A20 and UI acceptance remain in 4.1.
- 1.2: `cargo check --locked -p e-agent -p e-server --tests` built all six adapter dependencies and direct fixture callers. `cargo clippy --locked --workspace --all-targets --message-format short` passed with warnings. S06/S08/S11/S12: typed scope mismatch refused, duplicate and late response fenced, absent withdrawal answered on its own ID, approved revocation removed only the linked parent, the other binding retained its own consumption. The old actor also separates a withdrawal error from generic delivery rejection. `RuntimeEventKind::Operations` is not enabled at legacy receivers. Nonfatal handling here is within the driver; the operation-specific service reductions are section 3.
- 1.3: S01/S02/S18: `rustc --edition=2021 --crate-type=lib --emit=metadata` probes against the built adapter library: complete 27-field literal passed; separately omitting `prompt`, `interrupt`, or `ping` produced E0063, and substituting `Handler<Q, Prompt>` for `Handler<P, Prompt>` produced E0308. Controlled manifests also rejected duplicate owners, duplicate cleanup, incomplete transfer hooks and withdrawal without steering. Two workers shared one `Arc` and maintained independent outcomes. No invalid source retained.
- 1.4–1.5: `cargo test --locked -p e-agent-adapter --test dispatch -p e-agent-kernel --test operation_gate -p e-runtime --test worker_exit` passed 13 driver, 2 gate and 2 runtime cases. S15–S20/S22: a keyed reverse denial progressed during an unanswered setter, wrong-kind scope failed, takeover revocation suppressed step two and retained uncertainty, stale owner and step could not release the route, linked receipt order and transfer preserved evidence, dynamic ambiguity retired the worker. S09/S14/S16/S21/S22: an overtaken prompt wrote no bytes; a pre-ID stop awaited the exact target; a partial frame never acquired a stop suffix. Simultaneously full ingress, control and event lanes did not suppress the stop frame or independent cleanup failure. Verified teardown preceded one complete receipt batch. Lost sink, feature panic before/after commitment, reader loss and reducer panic all reached cleanup. Paused Tokio time exercised stop and drain deadlines and a one-hour idle interval; the driver waits on channels/notifications and the earliest live deadline, without a periodic timer. The controlled cleanup future verifies supervision, not a native process-tree implementation.
- `cargo test --locked -p e-agent-adapter --lib writer::tests` passed. `cargo test --locked -p e-server --test architecture` initially identified the new adapter-to-kernel edge; after updating the exact expected graph per design, all 12 passed. `cargo fmt --all -- --check`, `git diff --check` and `doco check worker-adapter-features` passed (unfinished stages 2–4 expected). See the [handoff](handoff.md) for the cutover constraints.

### Earlier slice and remaining verification plan

- Initial Windows fixture run: Codex `shared-steering` passed both acknowledgement orders; `shared-routes`, Pi `interrupt` and `controls` returned success during the staged build. These are not native CLI qualifications or resource comparisons.
- P2: the `pi_shared` steering fixture withheld the initial disposition until the cancellation arrived. On the original reducer `deferred` incorrectly removed the second reviewed ASAP. After separating withdrawal attempt and target IDs and requiring `withdrawn` for group clearing, `cargo test --locked -p e-agent --test pi_shared -- steering` passed, including ordinary withdrawal and stop cases.
- S21 (terminal failure only): `cargo test --locked -p e-runtime --test worker_exit` failed before the change with an empty queue after the last ordinary fact. It passed after reserving one terminal credit. This does not verify stop progress, writer saturation or process teardown.
- Steering slice (Windows, isolated fixtures): `cargo test --locked -p e-runtime --test worker_exit` passed both cases, including admission through a full command queue and refusal of a stale prompt target. `cargo test --locked -p e-agent-adapter --lib writer::tests` verified a split frame survives cancellation of a wait and excludes interleaving. `cargo test --locked -p e-adapter-pi --lib shared_steering::tests` verified an independently progressing second binding and interruption before writer reservation. Rebuilt `pi_shared` and `codex_native` and ran all five selectors below successfully. These checks do not exercise installed native CLIs.
- The earlier production steering slice still uses its two-slot preparation table and admitted-only priority port. Do not equate its ticket with the new general ledger, or a writer receipt with native delivery. Replace these paths per adapter; leave live acceptance to section 4.

Reconfirm harness selectors against the checkout at execution time. Follow the [testing guide](../../../../guides/testing.md) for installed CLI and platform prerequisites.

```sh
cargo test --locked -p e-agent --test pi_shared -- steering
cargo test --locked -p e-agent --test pi_shared -- interrupt
cargo test --locked -p e-agent --test pi_shared -- controls
cargo test --locked -p e-agent --test codex_native -- shared-steering
cargo test --locked -p e-agent --test codex_native -- shared-routes
cargo test --locked -p e-agent --test antigravity_native -- shared
cargo test --locked -p e-agent --test claude_native
cargo test --locked -p e-agent --test cursor_native
cargo test --locked -p e-server --test dsh_acp
cargo fmt --all -- --check
cargo clippy --all-targets
doco check worker-adapter-features
```

Add narrow cases at the existing service or adapter boundary for refusal, identity and timing gaps. Do not infer these outcomes from a trait declaration or source-text assertions. For Desktop, exercise Esc, row removal, cancellation and confirmation, the main stop button and a follow-up send with a live child and background command. For TUI, verify unchanged queue ordering and failure feedback. Use isolated workspaces and native loopback routes where available. Record test mode, adapter, scenario IDs, observable outcome, evidence location and any limitation here. Prior steering-fix evidence is baseline evidence, not a pass for this refactor.
