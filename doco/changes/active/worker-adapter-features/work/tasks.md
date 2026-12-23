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
  - Verification after reopening: the staged adapter checks below exercise pre-admission rejection, foreground clocks, callback admission, reconciliation after stop and scoped local effects. The integrated SDK, Pi dispatch and operation gate suites passed 37 controlled tests after `96cd6639` (12 installed cases ignored on this rerun).
  - Dependencies: 1.3
  - Design: [gate and ownership](implement.md#35-operation-gate), [input reduction](implement.md#36-input-reduction-and-control-progress)
  - Acceptance: Show exclusive admission, dependency-aware refusal, ordered native evidence, exactly one owner, checked multi-step writes and recovery after lease loss. Exercise [S15–S20 and S22](specs/worker-dispatch.md#acceptance-scenarios), including static and dynamic route ambiguity. Use existing kernel clocks and settlement rules.

- [x] 1.5 Implement independent stop admission, a serialized revocable writer, bounded publication and process supervision.
  - Verification after reopening: [SDK handoff](sdk-transport.md) and [ACP integration](antigravity-dsh-migration.md) cover ordered EOF and Windows process ownership. Integrated DSH `--dispatch` passed again after the Pi recovery merge.
  - Dependencies: 1.4
  - Acceptance: Verify simultaneous saturation, early stop, stuck or partially written frames, receiver loss and panic. Test deadlines with a controlled clock, not sleeps. Verify [S09, S14, S16, S21 and S22](specs/worker-dispatch.md#acceptance-scenarios), including no idle polling and a cleanup result independent of the event sink.

## 2. Migrate native workers

**Full access acceptance for 2.1–2.4 and 4.1:** Automatically approve every valid, correlated, one-time native tool request, including unfamiliar tools, arbitrary commands and paths outside the workspace. Check supported turn-scoped grants, ordinary child requests and pending reviews when switching to Full access. Verify the actual native reply, not just the absence of a dialog. Record which decisions remain native-only. Preserve [identity checks and native limits](../../../../specs/runtime-and-adapters.md#interactive-launch-permissions), explicit execution boundaries, authentication and persistent-policy restrictions. Verify that Automatic and Manual retain their own behavior after a downgrade.

- [x] 2.1 Migrate Pi, including its companion and consumption evidence.
  - Verification: [Pi adapter evidence](pi-migration.md). Shared steering and controls passed on rerun. Staged dispatch passed 27 tests including 12 installed loopback cases, detached approvals, scoped MCP continuations and nested recovery. External OAuth and browser behavior were not tested.
  - Dependencies: 1.5
  - Design: [P1–P3](specs/native-evidence.md#pi)
  - Acceptance: Immediate native steering still works. The context owns the pending ID, deadlines and withdrawal target. Preserve group scope confirmation, cancellation races, native deferral and independent interruption. Verify [S02, S07–S09 and S11](specs/worker-dispatch.md#acceptance-scenarios) without staging inserted messages until a tool boundary.

- [x] 2.2 Migrate Codex and exercise steering without withdrawal.
  - Verification: [Codex adapter evidence](codex-migration.md) covers controlled S04/S06/S09/S11 and restricted bindings. Reran `cargo test --locked -j4 -p e-adapter-codex --test dispatch_native` on integrated `6eaf9b12` after fixing linked retry and busy snapshot gating. Service wiring, installed steering and hosted approval checks remain for stages 3–4.
  - Dependencies: 1.5
  - Design: [C1–C2](specs/native-evidence.md#codex)
  - Acceptance: Preserve turn, thread and user-item correlation in both acknowledgement orders. Missing withdrawal produces an action error only, not a failed steer. Check restricted bindings separately. Verify [S04, S06, S09 and S11](specs/worker-dispatch.md#acceptance-scenarios).

- [x] 2.3 Migrate Claude Code and Cursor.
  - Verification: [Claude and Cursor evidence](claude-cursor-migration.md). Reran Cursor `dispatch_native` and Claude `claude_native -- --dispatch` after integrating `9b7e550b`. Both controlled paths passed. Signed-in Cursor Auto in an untrusted workspace remains a stage 4 live case; no trust was pre-granted.
  - Dependencies: 1.5
  - Acceptance: Verify [L1–L3](specs/native-evidence.md#claude-code) and [U1–U2](specs/native-evidence.md#cursor), including version-qualified lifecycle, trust, route readback, interrupt before replay and unsupported requests under [S03, S13 and S19](specs/worker-dispatch.md#acceptance-scenarios).

- [x] 2.4 Migrate Antigravity and DSH.
  - Verification: [ACP evidence](antigravity-dsh-migration.md). The DSH duplicate refusal race reproduced 3/20 before the fix and 0/20 afterward; the installed loopback peer now routes approvals correctly. Integrated `dsh_acp -- --dispatch` and `antigravity_native -- dispatch` passed after merging `41d60b5c`. Hosted execution and Unix teardown remain unverified.
  - Dependencies: 1.5
  - Acceptance: Verify [A1–A2](specs/native-evidence.md#antigravity) and [D1–D2](specs/native-evidence.md#dsh). Distinguish tool liveness, cancellation receipts and platform cleanup. Verify the unavailable detached-only interrupt and DSH's teardown-dependent publication order under [protocol gates](implement.md#protocol-specific-gates-without-driver-branches). Include [S03, S10, S13 and S21](specs/worker-dispatch.md#acceptance-scenarios). No per-adapter missing-handler stubs.

## 3. Switch service policy to operation results

- [x] 3.1 Integrate refusal settlement with the transcript and scheduler before enabling first attempts without preflight.
  - Integrated verification: [Stage 3 service checks](#stage-3-service-checks). DSH exercised actual non-write, removal, progress, FIFO delivery and paged history after restart. Pi and Codex exercised native consumption, interrupted delivery and binding fences. Readiness races also have injected reducer coverage.
  - Verification (reducer checkpoint): `cargo test --locked -j4 -p e-server --lib actor::recovery` passed 4 tests. The new controlled actor case failed before implementation at batch ingress. It now checks a readiness advance before refusal, a second attempt, unsupported hold through further progress, one unsettled original delivery, FIFO projection and ordinary dispatch of the same submission after settlement. Workspace formatting and `git diff --check` passed. Production still uses ordered workers; integrated write/history counts and remaining S03–S12 checks are pending.
  - Dependencies: 2.1, 2.2, 2.3, 2.4
  - Design: [steering transitions](implement.md#42-steering-waiting-and-bounded-retries)
  - Acceptance: A proven non-write closes only its prepared attempt; later ordinary input uses a new attempt with the same submission. Count native writes and history records. Keep a real `Flight::Steer` addressable even if projected as `Dispatched`; don't confuse it with an ordinary first prompt. Check wake-up ordering, no repeated retries, early removal, replacement binding and uncertain writes under [S03–S05, S11 and S12](specs/worker-dispatch.md#acceptance-scenarios).

- [ ] 3.2 Move withdrawal scope and main stop to the operation-specific evidence path.
  - Implemented and exercised through service IPC. Follow-up coverage includes takeover before and after acceptance, expiry, a late review, and stop before a reply. See [Stage 3 service checks](#stage-3-service-checks) for the remaining S08/S21/S23 limits.
  - Verification (reducer checkpoint): `cargo test --locked -j4 -p e-server --lib actor::recovery` passed 4 tests. Extended the controlled service case to select a Dispatched steer through `WithdrawAsap`, verify the exact target, no immediate success, one private refusal and both original unsettled deliveries still present. The legacy factory switch, pre-ingress stop, DSH retirement, review/stop races and subsequent production sends remain pending.
  - Dependencies: 3.1
  - Design: [withdrawal and interruption](implement.md#43-withdrawal-and-interruption)
  - Acceptance: Exact target and review ownership survive pending events. Stale approvals cannot affect newly queued items, even at equal counts. Stop never depends on approval or a successful withdrawal. Verify [S05–S10, S14, S21 and S23](specs/worker-dispatch.md#acceptance-scenarios), including stop followed by a fresh send.

- [ ] 3.3 Migrate service reducers for non-steering intents before deleting preflights.
  - Integrated controls, Record restoration, MCP, permissions, private jobs, child and handoff checks passed. See [Stage 3 service checks](#stage-3-service-checks) for the S19/S24 limits.
  - Supply an I/O-free live permission witness to managed worker launches. Verify revocation before commitment and reevaluation of pending parent and ordinary child requests on policy edits; never call the file-backed resolver under the ledger lock.
  - Verification (reducer checkpoint): `cargo test --locked -j4 -p e-server --lib -- actor::recovery permissions::` passed 8 tests, including the in-memory launch snapshot and revocation of a pending background grant across downgrade and re-upgrade. This is not evidence of native replies. The operation-specific reducers precede the coordinated sender transition; integrated Record, control, MCP, side and child outcomes remain pending.
  - Dependencies: 3.2
  - Design: [service obligations by intent](implement.md#45-other-operation-families)
  - Acceptance: Exercise [S13, S15, S17, S19 and S24](specs/worker-dispatch.md#acceptance-scenarios). Include [model readback under one lease](implement.md#worked-example-a-model-change-immediately-followed-by-input), [native controls and private reply](implement.md#native-controls-and-the-private-reply) including detached refusal and local compaction failure, temporary Record restoration, [keyed decisions and early stop](implement.md#review-and-interrupt-routing), MCP continuations, metadata jobs and handoff failures. Keep private results private and account for every hold on refusal.

- [ ] 3.4 Remove obsolete implementation gates and enable operation-first dispatch.
  - The production cutover is in place. Controlled service checks establish the real first attempts below, not all S25 launch profiles. No new client feature or public action was introduced.
  - Dependencies: 3.3
  - Acceptance: No first-attempt support preflight, server implementation matrix, duplicated legacy route or two-command probe. Retain independent controller, native safety, queue, Record, handoff and recovery constraints. Review runtime capability consumers individually; preserve disclosures required by the client contract. Verify [S03–S14, S18, S23–S25](specs/worker-dispatch.md#acceptance-scenarios) end to end, including a real first attempt through each previously gated path. Record the adapter-local change surface separately from the framework migration; demonstrate opt-in and opt-out using an existing qualified implementation, not a new public capability.

## 4. Verify and synchronize

**Cursor live acceptance:** Use Auto and a newly created, never-trusted local workspace. Select the directory explicitly in a new Desktop conversation with Full access before the first send. Do not pre-trust the directory, pass a trust override from the test harness, or acknowledge a trust dialog. Verify the first launch encounters the native trust requirement, the service authorizes the matching directory automatically under the [Cursor trust contract](../../../../specs/runtime-and-adapters.md#cursor-native-binding), and the original prompt runs exactly once with no visible trust or approval prompt. Capture launch evidence and Desktop screenshots. A pre-trusted run cannot pass this case. Do not reuse the directory for a fresh trust test.

**Live visual audit deliverable:** The independent S high reviewer must capture original, ordered Desktop screenshots for each agent (Pi, Codex, DSH, Antigravity, Claude Code, Cursor) and the actual browser screenshots obtained by that agent via Playwright MCP. Include the first send with Full access and route, tool progress, MCP invocation/result, playable scene and final rendered Markdown report. For Cursor include the fresh workspace and first successful response. Preserve any failure or visible approval prompt; mark missing evidence explicitly. Retain event and launch evidence for transient prompts that still images alone cannot rule out.

The reviewer assembles a numbered contact sheet per agent. The parent assembles one full-resolution overview PNG from those sheets with clearly labeled rows, agent, selected model (Auto for Cursor), stage, result and source frame IDs. Keep the original captures, per-agent sheets, overview and a Markdown index of relative paths in a durable local audit folder outside the disposable workspaces. Exclude private data from shared views, disclose redactions and provide the user the overview and links to the audit bundle. Use actual captures only; do not synthesize missing screens.

- [ ] 4.1 Run integrated validation and synchronize delivered contracts.
  - Dependencies: 3.4
  - Acceptance: Map actual evidence and explicit gaps to [S01–S25](specs/worker-dispatch.md#acceptance-scenarios). Use the scoped commands below, workspace formatting and Clippy, and isolated native checks where available. Recheck the affected [agent admission](../../../../specs/agent-admission.md) rows. Update architecture and runtime specs only for delivered behavior. Run `doco check worker-adapter-features`. Do not claim full acceptance from fixture-only coverage.

## Verification

**Status:** production service callers now use the dispatch SDK. Earlier checkpoint notes describe the tree when each checkpoint ran. No live account, paid model, installed-CLI certification or Desktop acceptance is claimed here. Stage 4 remains independent.

### Stage 3 service checks

Windows, isolated process fixtures and same-user IPC. Built the `e-agent` integration targets and `e-server` `dsh_acp` with `cargo test --locked -j4 ... --no-run`, then ran the resulting executables with the arguments below. All 21 scenarios exited 0. After the last non-recallability fix, reran Pi `steering`, `interrupt`, `receipts`, `controls` and Codex `shared-steering`, `shared-preview`; all six exited 0. Windows blocked an overlapping relink of the running Cursor fixture. The complete six-target build passed after that process exited. Reran `cargo test --locked -j4 -p e-server --test dsh_acp` after adding the early-removal assertion; it passed. Expected negative-case service failures are asserted by the peers.

- **S03–S06, S10–S12, S24:** `dsh_acp` observes Steering then Waiting on an admitted turn, removes the first refused head, queues another ASAP and AfterTurn and injects progress. The native log contains one launch, the source and the two remaining prompts in order, with no steering, cancellation or compaction write. Paged history after restart contains each exactly once. Detached compact did not launch. Options failed, bare compact succeeded locally and a single-turn cutoff returned its error. The same suite covers early cancellation, replacement, failed route readback, one-time native decisions, process loss and unowned cancellation.
- **S04–S09, S11, S23:** `pi_shared steering`, `interrupt`, `queue`, `callback-batches`, `receipts`, `btw`, `controls` passed. Stale group approval did not mutate the changed queue. Spontaneous deferral retained the original and its sibling. The replacement controller could not reuse a review token after takeover and disconnect. Stop worked both before group approval and after acceptance with a withheld native outcome. It cleared pending input and allowed a new send. Receipt order, missing receipts, child follow-ups, temporary and direct Records, failed restoration, disconnect, failed compaction readback with explicit reconciliation, reload and private MCP cancellation on takeover were exercised. The fixture releases the skill only after the associated echo and delays reload catalog readback after acceptance, not before the command reply.
- **S06, S11–S13, S15, S17, S19, S24:** `codex_native shared-steering`, `shared-routes`, `failed-handoff`, `shared-mcp`, `shared-preview`, `permissions`, `shared-children`, `background` passed. With a genuine in-flight steer, explicit withdrawal returned a private unsupported error. The original delivery remained uncertain until correlated consumption, and the AfterTurn stayed in place. Both evidence orders passed. The unattended peer checks actual parent and child replies and refusal privacy. `antigravity_native shared` and `managed`, and `claude_native` passed, including failure diagnostics and recovery.
- **Permissions and trust:** `cursor_native --full-access` and `--workspace-trust` passed. A pending Manual review was answered after promotion without restarting. A new explicitly selected workspace requiring trust recorded `ordinary`, `trust`, and exactly one original prompt. Invalid refusals, mismatched directories, denied trust, takeover, disconnect and changed launch targets did not authorize a send. These are controlled peers, not signed-in Cursor Auto. Extension confirmations, user questions, credentials, browser authentication and persistent policy are not one-time tool approvals.
- **Race checks:** A paused-clock actor case reproduced a late review winning over an already due private deadline. After the fix it returned exactly one timeout, no token and the correct queue phase. A separate case withheld the first reply, observed an immediate interrupt, injected a late review and verified one private response per action without settling either delivery. Correlated non-recallability during withdrawal changed the phase restored on refusal. A parallel `pi_shared receipts` run exposed different duplicate-confirmation errors before and after receipt; both paths now use the same rejection and the unchanged assertion passed on rerun. While tool artifacts are pending, unrelated wakeups no longer advance dependent work; a failed publication cannot retire a different binding.
- **Scoped checks:** `cargo test --locked -j4 -p e-server --lib -- shared_session::actor permissions:: delegation::` passed 22. The SDK `dispatch` suite passed 19, Pi `dispatch` passed 15 (12 installed cases ignored), kernel `behavior` passed 5 and runtime `worker_exit` passed 2. Codex and Cursor `dispatch_native` executables exited 0. These include SDK-level pressure, stop before ingress, partial frames, lost owners, restoration, ordered evidence, process cleanup and revocation; they are not end-to-end saturation tests. `cargo fmt --all --check`, `git diff --check` and `cargo clippy --locked -j4 --workspace --all-targets --message-format short` passed; Clippy emitted warnings.
- **Change surface / S18:** Pi opts into steering and withdrawal, Codex into steering alone, and DSH into neither. The same server operation handles all three; the adapter manifests and native evidence handlers determine the outcomes. Adapter-local changes cover DSH dispatch feedback, Codex non-recallability and Pi evidence ordering, extension expiration and stop/readback reconciliation. The framework changes cover envelopes, driver, actor, permissions, detached workers and launch sites. The existing compile and graph checks are recorded under 1.3. No new slot or synthetic protocol support was added.
- **Open evidence:** S14/S21 saturation and S19 interrupted transactions have controlled boundary coverage, not every simultaneous service race. S08/S23 do not exhaust both orderings of simultaneous native consumption and confirmed withdrawal, binding replacement during approval, or disconnect without a successor. S24 does not exhaust lost control replies, restricted bindings or all disconnect windows. The tests do not certify every adapter's child-policy downgrade race, external OAuth, installed launch profiles, Unix teardown or S25. These are coverage gaps, not identified design conflicts. No Stage 4 checks or archive action were performed.

### Stage 1 verification (Windows, 2026-12-23)

- Shared follow-up through `96634da3`: scoped `cargo test --locked -j4` runs passed for dispatch (18), kernel (3), runtime (2), Pi (7), ACP live pipes (1) and the Codex dispatch harness. Shared-crate Clippy passed with existing runtime warnings. These are not installed-CLI or production cutover results.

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
