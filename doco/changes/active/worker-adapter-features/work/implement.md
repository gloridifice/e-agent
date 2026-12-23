# Implementation design

## 1. Baseline and goals
At `master` (`ec5bbdde`), [lifecycle.rs](../../../../../crates/e-runtime/src/lifecycle.rs) defines `RuntimeHandle`, `RuntimeEndpoint`, bounded commands, binding-scoped events, `Support` and `Capabilities`. In the server actor, [eligibility.rs](../../../../../crates/e-server/src/shared_session/actor/eligibility.rs) qualifies steering with both a Pi/Codex check and capability evidence; [submissions.rs](../../../../../crates/e-server/src/shared_session/actor/submissions.rs) and [scheduler.rs](../../../../../crates/e-server/src/shared_session/actor/scheduler.rs) decide whether to issue it. Native workers such as [session_worker.rs](../../../../../crates/adapters/e-adapter-pi/src/session_worker.rs) and [worker.rs](../../../../../crates/adapters/e-adapter-codex/src/worker.rs) also match commands and reject unsupported operations.

The working tree additionally contains withdrawal, confirmation and main-stop changes from doco:pi-immediate-steering, including `CancelSteer`, `StopMain` and changes to steering evidence. Reconcile against the actual implementation before editing. Do not revert these paths or assume the baseline commit includes them. Target: [worker dispatch](specs/worker-dispatch.md).

## 2. Overall approach
- `e-agent-adapter` owns the shared native dispatch table, object-safe handler contracts and common missing-handler path. Each `e-adapter-*` crate constructs its table and owns its native context, transport, handshake and event parsing. Reuse compatible ACP behavior through `e-agent-acp`. Do not import sibling adapters or the server.
- `e-runtime` owns neutral command and event types, not feature objects. Keep `RuntimeHandle` non-generic. Commands and shutdown still travel to the worker; outcomes return asynchronously. Keep worker creation lazy and retain kernel timing, settlement and verified cleanup rules.
- `e-server` keeps the queue, controller and permission checks, route and binding selection, confirmation scope, history, callback policy and recovery. Remove only implementation preflights for migrated operations. Keep product restrictions and actual binding evidence. Do not replace backend lists with another list, bitset, query RPC or erased `FeatureQuery` on the handle.

## 3. APIs and data model
Planned worker-private shape, not existing Rust APIs:

```rust
enum Feature<T: ?Sized> { Supported(Box<T>), Unsupported }
struct Features<C> {
    prompt: Box<dyn Prompt<C>>,
    interrupt: Box<dyn Interrupt<C>>,
    steering: Feature<dyn Steering<C>>,
    withdrawal: Feature<dyn Withdrawal<C>>,
    // Other independent native operations follow the same rule.
}
```

Use explicit struct literals, no table default, blanket no-op handler or catch-all that silently disables new slots. Require prompt and interrupt for every adapter. Keep process initialization and shutdown mandatory in the worker lifecycle. Separate optional steering, withdrawal, approvals, questions, compaction, history export and other independently dispatched native controls. Use exhaustive command routing. A withdrawal implementation must have a steering implementation; validate the pairing at construction. No withdrawal slot is needed for server-owned waiting items.

Handlers are stateless `Send + Sync` objects using `&self` and the worker's `&mut C`. Share `Arc<Features<C>>` among workers with the same adapter implementation; never capture session configuration, transports, pending operations or mutable state in the table. Each worker exclusively owns those in `C`. Use typed handler inputs, e.g. `steer(&self, ctx: &mut C, operation: OperationId, prompt: PromptInput) -> Dispatch`. `Dispatch` describes immediate refusal, synchronous completion or a pending native operation. Initiate bounded I/O and return control to the worker loop; never await native settlement inside a handler. Retain native loop differences rather than adding a global context lock.

## 4. Algorithms and rules
1. The actor selects an operation using conversation policy. For eligible same-route ASAP during a run, reserve the submission and operation before dispatch. Keep native turn correlation checks in the worker. The server may use readiness transitions to release a prior hold, not require a static implementation advertisement before the first attempt.
2. The common dispatcher resolves the slot. Missing means `Unsupported` without native I/O. An implemented handler checks live restrictions before writing. Return `Unavailable` for a temporary precondition, distinct from a policy denial. A refusal is an operation result, not termination of the worker loop.
3. Express `Success`, `Unsupported`, `Unavailable`, `Failed` and `Uncertain` as typed runtime outcomes. Reuse existing correlated events and error kinds where precise; add the missing temporary-unavailability distinction. Preserve specific reasons, cancellation, confirmation, cleanup status and consumption records. Do not add a second completion for the same effect. A pending operation is not a success. Match binding, operation and operation kind, including withdrawal targeting an original steer. Reject stale or duplicate transitions.
4. Unsupported steering holds the same queue item for ordinary dispatch after settlement; suppress further steering attempts on that binding for the current run. Temporary refusal holds until relevant new readiness evidence or settlement. Record the hold against the attempt and run, not as adapter metadata. Reconcile readiness changes arriving during the attempt so a wake-up is not lost. Unrelated events cannot trigger retries. Never convert a failed explicit control into another action. Convey the reason to the requester. If a write may have succeeded, preserve uncertain delivery and use existing recovery, never automatic replay.
5. Preserve the independent stop path even during withdrawal or a held steer. Discard queued input under server policy, retain real consumption evidence and prevent late deferral from reviving discarded work. Shutdown still uses the separate stop channel. Never treat a deadline as proof of cancellation.

## 5. Fixed decisions and discretion
Fixed: typed immutable tables, explicit slots, exclusive contexts, operation-first dispatch, correlated evidence, no server feature lookup and no change to client or storage ABI. Existing capability reports may still carry negotiated facts needed for client display, safety or admission, but not a second hand-maintained implementation matrix. Derive any required implementation description inside the worker. Product admission checks remain independent of native support. Local discretion: file layout, concrete handler names, object-safe bounded I/O helpers and reuse of existing outcome payloads. No blocking design decisions remain.

## 6. Verification and documentation impact
Use the [acceptance scenarios](specs/worker-dispatch.md#acceptance-scenarios) and the existing Pi and Codex steering fixtures, including both Codex reply orders. Exercise unsupported and unavailable paths with native write counts, concurrent contexts, late replies and independent stop. Verify each adapter's supported controls and intentional refusals with scoped service tests and isolated native checks where available. Update current architecture and runtime contracts only alongside implementation. No persistence migration, new ADR, README change or user key change is planned.
