# Execution tasks

- [x] 1.1 Audit producers, consumers, ownership and verification seams in parallel.
  - Acceptance: Record concrete files, symbols, invariants and omissions by domain in [implementation](implement.md) or linked inventory.
- [x] 1.2 Cross-review and revise the design before implementation.
  - Dependencies: 1.1
  - Acceptance: Resolve high-risk findings, close ownership and compatibility decisions and rerun Doco validation.
- [x] 2.1 Migrate foreground execution and binding/recovery transitions under actor ownership.
  - Dependencies: 1.2
  - Acceptance: [Scenarios 3–4](specs/session-behavior.md). Demonstrate phase-specific ownership, qualified settlement, startup, handoff, stop, cleanup and stale-event handling.
- [x] 2.2 Migrate submission and callback delivery; integrate guarded scheduling.
  - Dependencies: 2.1
  - Design: [Queue-only admission behind the live restoration hold](decisions.md#approved-clarification-queue-behind-an-unconfirmed-record-restore).
  - Acceptance: [Scenarios 1–5](specs/session-behavior.md). Verify dispatch and consumption identity, queue priority, withdrawal, deferred steering, wake-up, hold release and no replay after uncertain results.
- [ ] 2.3 Centralize composer capabilities and integrate affected clients.
  - Dependencies: 2.2
  - Acceptance: [Scenarios 1, 2 and 6](specs/session-behavior.md). Verify idle plus background, pending previews, working, blocked and compacting input across supported surfaces without changing transport or preview semantics.
- [ ] 3.1 Verify the integrated change and reconcile documentation and overlapping work.
  - Dependencies: 2.3
  - Acceptance: [All scenarios](specs/session-behavior.md). Record targeted suites and realistic workflows, formatting, Clippy, compatibility, documentation and Doco checks. Identify any unverified paths before completion.

## Verification
1.1: Five independent read-only source audits, reconciled in the [inventory](inventory.md). Cross-checked `Transcript::busy`, `Scheduler::set_foreground`, actor order, master observer diff and Pi resume delta.

1.2: Independent cross-audit and source verification of speculative batch validation, callback overlap, queue Undo, resource lifetimes, Pi raw status and snapshots. [Design decisions](decisions.md) resolve the findings, including tool-step parity without widening LAN redaction. `doco check session-state-machines` passed with pending task warnings. No implementation checks had run at design approval.

2.1–2.2: `cargo test --locked -j 2 -p e-server --lib shared_session::actor:: -- --test-threads=2` passed 65 tests, including retirement identity and cleanup, pre-echo Stop All, qualified release, lost acknowledgment, late refusal, exact rollback, selection rotation, callback overlap and repair. `cargo test --locked -j 2 -p e-server --test architecture` passed 13 tests. The isolated `pi_shared` executable passed `idle-command`, `callback-batches`, `interrupt`, `queue`, `steering`, `checkpoints`, `resume` and `convergence` individually. Run with `cargo test --locked -j 2 -p e-agent --test pi_shared -- <case>`. The idle case used a temporary server, native protocol fixture and real ledger. The command could not finish before the second echo; one callback entered and the native log contained exactly one worker start and two ordinary prompts. This was not a live provider run. Queue and convergence now explicitly keep project memory off in their temporary config: revoking memory on detach otherwise requires a new worker and violates their single-worker precondition. No production refresh rule changed.

**Resolved design decision (2.2, scenario 4).** `pi_shared -- controls` twice rejected request 13 at line 1014 of [the controls fixture](../../../../../crates/e-agent/tests/pi_shared/controls.rs) with `Another operation or decision is still active`. The fixture expects admission behind an uncertain Record restore, no dispatch, then interrupt/readback and one later dispatch. The approved assumption was that existing guards already allow this. In the 4b93b203 source and this branch, `records::hold_record` keeps a busy Held operation and marks the row uncertain. `Actor::recovery_state` and kernel `Recovery::state` project NeedsEnd; `submissions::prepare_controller_send` rejects a busy operation. Simply bypassing that guard would let `insert_submission`/`Scheduler::replacing` displace the unresolved head on direct input. Baseline source inspected, not independently executed. The maintainer approved queue-only admission behind this exact live restoration hold, protecting the original row and other recovery fences. `cargo test --locked -j 2 -p e-agent --test pi_shared -- controls` passed with the unchanged fixture: request 13 queued without dispatch, request 14 triggered reconciliation, the original body ran once and the dependent prompt followed confirmed baseline restoration.

2.3: Scoped `cargo test --locked -j 2` passed `-p e-agent --bin e shared_frontend::` (11), `-p e-tui --lib runtime::controller::` (80), `-p e-client --lib conversation::` (26). The actor suite exercises actual LAN projection and snapshot reconstruction across a tool end and matching compaction. Ten isolated Desktop tests passed (GPUI keyboard and pre-attach outbox, working-only and compaction intent, IPC stale decision and child-only input, buffered send recovery and Bot receipts). No installed desktop or existing user session was used. iOS runtime, live provider and integrated pointer acceptance remain unverified.

3.1: `cargo fmt --all --check` and `cargo clippy --workspace --locked --all-targets -j 2` passed (warnings). Current architecture updated; no IPC, LAN, database, or adapter format changes. The active change remains open for the Record decision, integration with the separate observer work and final acceptance. Concurrent Cargo work prevented a final rerun after the TUI AfterTurn tip gating change; direct `rustfmt --check` passed on the three tip-related files. Rerun workspace formatting and Clippy, `cargo test --locked -j 2 -p e-tui --lib -- tips:: compaction key_mapping_queue_submission_and_cancel_are_remapped_without_fallback`, and the [mobile production graph check](../../../../guides/testing.md#client-composition) with `mobile --package e-mobile --graph-only` when free. `doco check session-state-machines` passed with open-task and blocker warnings.

### Integration recheck for #47 (development only)

At `f1d65be4`, the observer reconciliation (`4e79cfb7`), Record hold fix (`feab13a0`), shared composer policy (`3702d44e`) and TUI tip gate (`9f9540b2`) are present. No replacement scheduler or additional composer state is needed for queued child callbacks. Desktop separates outbox visibility from `input_mode`; TUI observes raw session status and live timeline facts before display normalization; mobile publishes and checks the shared mode before sending. The matching Record hold accepts queued work without dispatch or replacement of its unresolved head.

With the #42 changes applied, the isolated `pi_shared` cases `controls`, `queue`, `steering`, `interrupt` and `callback-batches` (including `idle-command`) passed. Scoped TUI tests passed (89: controller, tips, compaction, remapped input and callback rows). Desktop tests passed (15: callback layout, child-only and working input, keyboard, buffered sends, stale approvals, observer, recovery and Bot receipts). The Desktop and mobile production dependency graph checks passed. These checks used fixture protocols and test clients, not a live provider or an iOS device.

At `eb634bc2`, the final scoped runs passed: `e-server` actor, delivery, context and visitor projection (80), server architecture (13), `e-client` conversation (26), `e-runtime` session and IPC/LAN checks (12), Pi `callback-batches` and Codex `grouped-delegation`. `cargo fmt --all --check`, `cargo clippy --workspace --locked --all-targets -j 2` (warnings), `git diff --check` and both active Doco checks passed mechanically. A hidden Windows fixture at 2400 × 1600, scale 2, showed the ordinary Send button after a click and typed draft while one result waited and two children ran. No live request was sent from that window.

The lifecycle refactor itself retains its transport contract. The separate [queued callback change](../../queued-child-callbacks/proposal.md) introduces task group and redacted command metadata for #42; its client/service version change is not evidence of compatibility with older peers. Keep 2.3 and 3.1 open for independent review of the combined build and remaining surface checks.
