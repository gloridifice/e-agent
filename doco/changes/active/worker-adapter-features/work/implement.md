# Implementation design

## 1. Baseline and goals

The [target contract](specs/worker-dispatch.md) describes observable behavior. The types below are proposed internal APIs, not claims about the current implementation.

### Where the split is today

Baseline: `master` at `fcbf4ae3` includes the queued input withdrawal work from doco:pi-immediate-steering. Preserve `CancelSteer`, the withdrawal review, `StopMain` and the distinction between an initial input awaiting echo and a queued steer. The working tree also contains the evolving design and the separate, unselected doco:ecs-adapter-features alternative. No ECS dependency or second execution path is part of this design. Recheck the actual checkout before migration. Code is evidence of where to investigate, not specification. Use the [six native evidence checks](specs/native-evidence.md) to challenge the code and fixtures before moving each path.

| Current entry point | What to keep | What to change |
|---|---|---|
| [lifecycle.rs](../../../../../crates/e-runtime/src/lifecycle.rs), [action.rs](../../../../../crates/e-runtime/src/action.rs) | Non-generic handle, bounded channels, identities, request payloads and typed evidence | Express temporary refusal separately from unsupported, terminal rejection and uncertain effects. |
| [eligibility.rs](../../../../../crates/e-server/src/shared_session/actor/eligibility.rs) | Controller, binding, cleanup, workspace, decision and operation holds | `Evidence::ready` currently qualifies steering against Pi/Codex and advertised support. Remove implementation checks from dispatch, not independent restrictions. |
| [scheduler.rs](../../../../../crates/e-server/src/shared_session/actor/scheduler.rs), [submissions.rs](../../../../../crates/e-server/src/shared_session/actor/submissions.rs) | Submission ownership, FIFO within class, route selection, one in-flight steer and distinct main stop | Separate policy eligibility from native readiness. Replace the permanent per-item deferral assumption with reason-specific wake-ups. |
| [actor.rs](../../../../../crates/e-server/src/shared_session/actor.rs) | Serialize actions and event reduction, reject stale bindings, publish queue and notices | Handle refusals by operation kind before generic errors. Today `SteerDeferred` assumes Pi and a rejected steer can fail the submission. Neither is a general rule for an absent handler. |
| [live_transcript.rs](../../../../../crates/e-server/src/live_transcript.rs) | Prepare delivery before a possible native write; require evidence for consumption | Settle a known non-write without appending a user message. Do not settle a steer merely because cancellation failed. |
| [adapter infrastructure](../../../../../crates/e-agent-adapter/src/lib.rs) | Shared process, permission, MCP and framing support | Add worker-local feature traits, table and routing. Keep protocol DTOs in the owning adapter. |

### Why use operation results?

A support bit cannot answer whether the current turn has the required identity, whether a message was already consumed, or whether a lost reply followed a native write. A separate support query also races with the action. Instead, check the slot and native preconditions when handling the request. For a worker without steering the first attempt costs a bounded local command and refusal plus the existing durable delivery preparation and rejection writes. It does not issue a native probe or a repeated query on every update. Hold the refused attempt as described below.

## 2. Overall approach

```text
conversation actor                       native worker task
------------------                       ------------------
authority, route, queue                  RuntimeEndpoint
reserve operation and delivery    ---->  classify command, preserve identity
RuntimeHandle / CommandEnvelope          immutable Features<C> + binding-local CtxHandle
                                         | absent: correlated refusal
                                         | present: drive an async feature future
                                         |          prepare -> await evidence -> finish
                                         I/O, deadlines and stop continue independently
reduce RuntimeEvent               <----  correlate operation and evidence
persist, publish, reschedule
```

`e-runtime` owns the neutral command and event vocabulary. It must not depend on a native handler trait. `e-agent-adapter` owns the common dispatcher and the mandatory/optional distinction. Each native adapter builds its own table and supplies a concrete context. Share an ACP helper through `e-agent-acp` only where its semantics match; do not import a peer adapter. Add the workspace `e-agent-kernel` dependency to `e-agent-adapter` for the pure gate, never the reverse. Reuse `timing::{Readiness, PromptClock, StopClock, Budget}`, `turn::{Turn, Fence}`, `progress::Activity` and `recovery::Recovery` at their existing ownership boundaries. The gate consumes qualified settlement; it does not implement a second version of `Turn`, infer idle from elapsed time or clear a cleanup hold. Keep detached-turn, actor and worker evidence scoped to their own obligations.

The server never holds `Features<C>`, `Arc<dyn FeatureQuery>` or a derived `FeatureSet`. It does not send `Supports(X)` before `X`. Keep `RuntimeHandle` usable by the same actor when Pi is replaced by Codex. Switching workers replaces the binding, not the queue owner. Keep lazy activation: no request solely to discover support may start a conversation worker.

### Decision ownership

| Question | Owner |
|---|---|
| Is this controller allowed to make this request on this conversation? | Server, before reserving an operation. |
| Is this a local queue edit, a same-route steering attempt, a handoff or an ordinary send? | Server scheduler. |
| Is there an implementation for the requested native behavior? | Worker dispatcher only. |
| Is the live CLI, turn or request in a state that permits the native action? | Adapter handler, at the point of execution. |
| Did the native agent accept, consume, reject or stop the operation? | Worker reports the strongest correlated evidence it has. |
| Should a queued message wait, fail, be discarded, or require recovery? | Server, using the request's intent and that evidence. |

`Ready` and `CapabilitiesChanged` may still carry negotiated permissions, session facts and existing user-facing disclosures. A capability advertisement never grants authority. Do not use those events to maintain a second static dispatch table. Do not remove backend identity from launch, route selection, native restrictions, admission, display names or verified recovery policy simply because it disappears from handler selection.

## 3. APIs and data model

### 3.1 Immutable behavior and binding-local state

`C` is the concrete adapter's **handle type**, not its entire mutable state. Each feature receives an owned clone of that handle. Clones for one binding address the same state; a second binding gets a fresh state and RPC endpoint, even when it reuses the same immutable table. Illustrative signatures, not a new public API:

```rust
enum Feature<T: ?Sized> {
    Supported(Box<T>),
    Unsupported,
}

type FeatureFuture<T> = Pin<Box<dyn Future<Output = Finish<T>> + Send + 'static>>;

trait Steering<C: Context>: Hooks<C> {
    fn steer(&self, ctx: C, lease: OpLease<Steer>, request: SteerRequest)
        -> FeatureFuture<SteerEvidence>;
}

trait Withdrawal<C: Context>: Hooks<C> {
    fn withdraw(&self, ctx: C, lease: OpLease<Withdraw>, request: WithdrawRequest)
        -> FeatureFuture<WithdrawalEvidence>;
}

struct FeatureSlots<C: Context> {
    prompt: Box<dyn Prompt<C>>,
    interrupt: Box<dyn Interrupt<C>>,
    steering: Feature<dyn Steering<C>>,
    withdrawal: Feature<dyn Withdrawal<C>>,
    // One explicit slot per remaining independent behavior.
}

struct Features<C: Context> { slots: FeatureSlots<C>, routes: Routes<C> }

#[derive(Clone)]
struct PiCtxHandle {
    state: Arc<Mutex<PiState>>,
    rpc: PiRpcClient,
}
```

The boxed future is one object-safe spelling of an async operation. The method takes `&self` only to construct the future, which owns its request and context handle and does not borrow the dispatcher. Keep `C` cloneable and sendable; do not require the entire native process or reader to be cloneable. The worker tracks the future until completion or explicit reconciliation. `'static` here means no borrowed stack data, not a detached task.

- Construct the immutable table once per concrete adapter implementation, share it by `Arc` across its workers and release it when the owner and workers drop their references. No per-command table construction or locking. A zero-state handler is valid. Store no connection, credential, pending operation, timeout, mutable cache or per-binding flag in a handler. `&self` alone does not forbid interior mutability; review this invariant explicitly.
- Build complete `FeatureSlots<C>` literals without a default or catch-all. Only `Features::try_new(slots)` can construct the validated table used by the dispatcher. Require steering when withdrawal is present. Missing fields or a handler for the wrong context fail compilation; an inconsistent pair fails construction before native I/O. A mandatory handler must not just return unsupported.
- A single helper resolves `Feature::Supported` to a borrowed handler or returns a typed operation refusal. Only the dispatcher performs the missing-slot check. Handlers do not need to reproduce it. The worker may still reject an implemented behavior for dynamic restrictions.

#### Example: two workers, one shared table

The following sketches use illustrative names. The `...` in each table stands for other explicitly initialized fields, not a default fallback.

```rust
// Built once by the Pi adapter, not by the server.
let pi = Arc::new(Features::try_new(FeatureSlots::<PiCtxHandle> {
    prompt: Box::new(PiPrompt),
    interrupt: Box::new(PiInterrupt),
    steering: Feature::Supported(Box::new(PiSteering)),
    withdrawal: Feature::Supported(Box::new(PiWithdrawal)),
    // ...
})?);
let a = Worker::new(Arc::clone(&pi), session_a);
let b = Worker::new(Arc::clone(&pi), session_b);

// Constructed separately in the Codex adapter.
let codex = Arc::new(Features::try_new(FeatureSlots::<CodexCtxHandle> {
    prompt: Box::new(CodexPrompt),
    interrupt: Box::new(CodexInterrupt),
    steering: Feature::Supported(Box::new(CodexSteering)),
    withdrawal: Feature::Unsupported,
    // ...
})?);
```

The table does not change when A becomes idle or B obtains a new turn ID. If a particular Pi binding lacks a required extension handshake, the handler refuses that attempt without disabling steering in other sessions. The Codex table has no withdrawal handler at all. These two cases produce different outcomes without asking the server to distinguish Pi from Codex.

#### Feature registration and domain state

Use the explicit literals above, not `registry.steering(...).build()` with omitted fields. The examples elide unrelated fields for readability only. Production manifests must use all named fields, including explicit `Feature::Unsupported`, without struct update, default, wildcard, generated opt-outs or per-adapter feature lists that silently ignore new slots. Compile all six manifests together. The adapter's `manifest()` returns `FeatureSlots<Self::Context>`; `Features::try_new` traverses those slots exhaustively and installs hooks only for supported entries. Every independent new behavior adds a field, not a variant hidden behind a generic command handler.

```rust
// Interface sketch: C fixes the adapter's decoded key, frame and state types.
trait Hooks<C: Context>: Send + Sync {
    fn register(&self, routes: &mut Routes<C>);
}

impl Hooks<PiCtxHandle> for PiSteering {
    fn register(&self, r: &mut Routes<PiCtxHandle>) {
        r.handle(PiKey::ExtensionStatus, STEER_TAG, Self::on_status);
        r.handle(PiKey::CustomMessageEnd, STEER_TYPE, Self::on_final);
        r.observe(PiFact::SettlementCandidate, Self::on_settlement);
        r.on_timeout(Self::expire);
        r.on_cleanup(Self::reconcile);
    }
}
```

Each operation trait extends `Hooks<C>`; its object-safe registration takes `&self` and stores stateless function pointers, not references into the table. The adapter codec supplies envelope keys and native secondary tags, not a growing enum of feature names. A hook registers a typed `(key, tag)` selector local to that adapter; use the existing native discriminant or field path, not UI text. For Pi, `STEER_TAG` identifies the companion status key and `STEER_TYPE` identifies the private custom message type. ID-only responses instead use [dynamic correlation](#ordered-protocol-evidence). Validate duplicate exact owners, duplicate lifecycle hooks for the same slot and invalid dependencies before launch. Resolve all discriminators before mutation; ambiguous matches are a protocol fault, never first-match wins. No handler gets a raw process, detached task or unrestricted cross-domain state. Keep implementation, registration, protocol matching, timeout and cleanup together, e.g. Pi steering and withdrawal may share a `steering` directory. Store `PiState { gate, steering: SteeringState, ... }` per binding with private Rust fields and narrow typed accessors, not an `Any` map. One domain may serve several slots. Only one slot installs the shared native reducer. Neither a new adapter nor a new wire vocabulary is promised to be a one-file change.

#### What belongs in a context?

| Owner | Contents | What must not escape |
|---|---|---|
| Shared behavior table | Stateless feature implementations and explicit unsupported slots | No credentials, pending calls or session-specific flags. |
| Binding-local state | Native session and turn identity, negotiated restrictions, current model, readiness, in-flight operations, deadlines, cancellation and restoration obligations | No lock guard, mutable reference or borrowed collection entry returned to a feature. |
| Cloneable context handle | Private state access through synchronous methods; an RPC client for submitting requests and waiting for correlated evidence | No raw process owner, independent reader or permission to write arbitrary frames out of order. |
| Worker and transport driver | Process lifetime, command receiver, shutdown signal, native input stream, serialized output, event publication and supervised futures | No adapter-specific sequence such as how to verify a model change. |
| Server | Conversation, controller, queue, confirmation scope, durable history and recovery policy | No live context, native connection or feature table. |

For Pi, `PiAdapter` and the pending state in [the steering reducer](../../../../../crates/adapters/e-adapter-pi/src/dispatch_worker/steering.rs) inform the state split. Keep `PiProcess` and its inbound stream outside the lock. For Codex, separate the active thread/turn and pending operations in [worker.rs](../../../../../crates/adapters/e-adapter-codex/src/worker.rs) from the process and reader in [wire.rs](../../../../../crates/adapters/e-adapter-codex/src/wire.rs). These are migration examples, not a requirement that the adapters use identical state fields.

### 3.2 Dispatch inventory

Route both `RuntimeCommand` and nested `AgentRequest` exhaustively. Use an adapter-neutral classification in the dispatcher, not a second per-backend match. This is the migration boundary for current command families:

| Request family | Routing rule |
|---|---|
| Ordinary `Input`, `Interrupt` | Required distinct handlers. The ability to interrupt does not depend on any queue feature. An idle run is a live-state question. |
| `Steer`, `CancelSteer` | Separate optional slots. Native withdrawal targets an existing steer. `ClearAsap` is a distinct whole-queue operation where already exposed, never an implicit substitute for individual withdrawal. |
| `ModelGet`, `ModelSet`, `Ping`, `CapturePromptState` | Route separately where support differs. Keep model readback and Record preparation fences. Do not treat a catalog as proof of an applied route. |
| `DecideApproval`, `ApprovalAnswer`, `AnswerQuestions`, `CancelQuestions` | Preserve review identity, decision scope and distinct native reply forms. Do not let an implemented handler answer a review the server did not authorize. |
| `Command`, `Mcp`, `GenerateText` | Keep structured controls distinct from arbitrary command text. Route an already classified native compaction request to its handler without reinterpreting raw user text or bypassing policy. |
| `History`, `ExportHistory`, `PrepareBranch`, `Attach`, `ListSessions`, `NewInput` | Keep independent session-management operations distinct. Existing internal-only requests remain internal-only. No new public entry points. |
| `HostToolResponse`, `Record` | Preserve tool call ownership. `Record` is an envelope: retain its identity and restrictions while routing the underlying operation exactly once. Do not silently unwrap a restricted request into an ordinary send. |
| Startup, native reads, timeouts, process exit, shutdown | Remain worker lifecycle paths, not optional features. Keep the separate shutdown signal. |

#### Manifest example and migration map

This is the proposed complete Pi literal for the operation vocabulary above. `Supported` and `Unsupported` below are the two `Feature` variants. MCP is a closed subtable so support for a catalog does not imply support for configuration changes. Related sub-actions of an existing workflow retain one owner. `Compact`, compaction route edits and reload are typed internal controls, not new user commands. Private wire keys remain in the adapter. The names describe target handlers, not a claim of existing Rust symbols or broader protocol qualification.

```rust
fn manifest() -> FeatureSlots<PiCtxHandle> {
    use Feature::{Supported, Unsupported};
    FeatureSlots {
        prompt: Box::new(PiPrompt),
        interrupt: Box::new(PiInterrupt),
        steering: Supported(Box::new(PiSteering)),
        withdrawal: Supported(Box::new(PiWithdrawal)),
        clear_asap: Supported(Box::new(PiClearAsap)),
        model_get: Supported(Box::new(PiModels)),
        model_set: Supported(Box::new(PiSetModel)),
        ping: Supported(Box::new(PiPing)),
        capture_prompt_state: Supported(Box::new(PiCapture)),
        record: Supported(Box::new(PiRecord)),
        command: Supported(Box::new(PiCommand)),
        compact: Supported(Box::new(PiCompact)),
        compaction_route: Supported(Box::new(PiCompactionRoute)),
        reload: Supported(Box::new(PiReload)),
        decide_approval: Supported(Box::new(PiToolDecision)),
        approval_answer: Supported(Box::new(PiConfirmation)),
        answer_questions: Supported(Box::new(PiAnswer)),
        cancel_questions: Supported(Box::new(PiCancelQuestions)),
        mcp: McpSlots {
            get: Supported(Box::new(PiMcpGet)),
            save: Supported(Box::new(PiMcpSave)),
            action: Supported(Box::new(PiMcpAction)),
            reload: Unsupported,
            continuation: Supported(Box::new(PiMcpContinue)),
        },
        generate_text: Supported(Box::new(PiGenerate)),
        history: Unsupported,
        export_history: Unsupported,
        prepare_branch: Supported(Box::new(PiBranch)),
        attach: Supported(Box::new(PiAttach)),
        list_sessions: Unsupported,
        new_input: Supported(Box::new(PiNewInput)),
        host_tool_response: Unsupported,
    }
}
```

| Adapter | Other proposed manifests: implemented slots in addition to mandatory prompt and interrupt | Conditions, not extra support probes |
|---|---|---|
| Codex | Steering, ModelGet/Set, Ping, DecideApproval, Answer/CancelQuestions, Compact, MCP get/reload, ListSessions, ExportHistory | Shared qualified steering and bare compact only. Preserve sandbox and profile restrictions. No Withdrawal. Detaching a private MCP reply is not a native cancel. |
| Claude Code | ModelGet/Set, Ping, DecideApproval | Idle route control, exact ordinary text and supported version. |
| Cursor | ModelGet/Set, DecideApproval | Trust and workspace checks are launch obligations, not runtime permission slots. |
| Antigravity | ModelGet/Set, Ping, DecideApproval, ListSessions, Command | Only the permitted read-only mode query; no mutation inferred from the presence of a command handler. |
| DSH | ModelGet/Set, DecideApproval | Qualified session and live setter evidence; cancellation may require retirement. |

Every unlisted slot in these five summaries must be an explicit `Unsupported` in source. This is a migration checklist, never a service registry. Validate it against caller obligations and [native evidence](specs/native-evidence.md), not wildcard matches. Distinguish tool decisions from extension confirmations even if their wire encoding is shared. Today Pi maps a tool decision to `ApprovalAnswer` before dispatch. Move that mapping into `PiToolDecision` as described in [the review path](#review-and-interrupt-routing). Preserve runner-owned Pi discovery, application history pagination and branch/side preparation; an empty history placeholder or silent list no-op is not a native implementation. Trace direct callers before changing placeholder behavior; preserve required empty/end-of-history results at the owning frontend or runner. Restrict `ClearAsap`, `Attach` and `NewInput` to already qualified modes. A non-shared Pi queue operation never substitutes for shared selective withdrawal. Detached discovery, subscriptions, launch trust and private companion/host task endpoints are not general feature entry points.

A table describes code the adapter has, not what this particular CLI version or sandbox permits. A live handshake can narrow availability but cannot supply an unregistered implementation. Existing application-side fallbacks remain service policy and must not be triggered by generic error strings.

### 3.3 Start versus finish

The dispatcher starts an eligible feature without awaiting it inline in the only command or native-read loop. A pending future is not an operation result. The feature may await several native exchanges and validate their combined evidence. The worker continues to drive I/O, deadlines and other eligible work. Reuse existing result-bearing events rather than publishing both a generic success and a specialized receipt.

```rust
enum OperationOutcome<T> {
    Success(T),
    Unsupported,
    Unavailable(HoldReason),
    Failed(RuntimeError),
    Uncertain(RuntimeError),
}
```

`Finish<T>` is a sealed return token, not a second result vocabulary. Only consuming a lease can construct it. `lease.finish(outcome)` submits a checked completion; `lease.handoff()` transfers future progress to the registered reducer. Both update the entry synchronously before returning the token, so dropping an unpolled task result cannot lose ownership. A caller-visible refusal is an answer to one attempt; it is not a `?` that exits the worker. `T` stands for the operation-specific evidence. In particular, a bare `()` cannot stand in for a consumed steering record. Existing `RuntimeErrorKind::Unsupported`, `Rejected`, `Uncertain`, `Cancelled`, `Transport` and `CleanupUnconfirmed` retain their meanings. Add a typed temporary refusal where necessary; do not infer it from `Rejected` text. `Failed` is a definitive outcome for the requested operation, not a general assertion that a parent operation was undelivered. If the effect is unknown, use `Uncertain`.

#### A feature owns the workflow, not the transport

For example, a feature that changes a model can submit the native request, await acknowledgement, obtain the necessary readback and verify the effective model. It need not return a second command enum for a generic worker to interpret. The adapter decides which replies and notifications constitute success. A steering workflow has the following shape. `stage_and_transfer` reserves writer capacity asynchronously without holding the lock. Its synchronous commit installs the revocable frame, correlation, deadline and reducer ownership together before exposing the frame to the writer. On failure it consumes the lease through checked non-write completion. It does not wait for native consumption.

```rust
// Inside a feature implementation; the helpers are illustrative.
Box::pin(async move {
    let frame = match ctx.prepare_steer(&lease, request) {
        Ok(frame) => frame,
        Err(refusal) => return lease.finish(refusal),
    };
    ctx.stage_and_transfer(lease, frame).await
})
```

1. **Prepare, synchronously.** Under a short internal lock, inspect the relevant native state and register the attempt before any reply can arrive. Return owned data identifying the binding, target run, operation and relevant state version. No transport call or wait while locked.
2. **Wait without a guard.** Submit through the binding's RPC client. The worker's single reader handles replies, unsolicited events and reverse requests in wire order. Adapter-specific correlation routes the evidence to the correct waiter. A feature must never read the shared stream itself. Preserve evidence that arrives before the request acknowledgement.
3. **Finish, synchronously.** Reacquire the lock inside the context method, check that the evidence belongs to the original attempt, and apply the transition once. An expired attempt cannot overwrite the current turn. Genuine late evidence still needs accounting for its original operation. Return owned results for publication after releasing the lock.

All state access is through short synchronous methods. Do not expose the mutex or hold a guard across `.await`, blocking I/O, channel capacity waits, callbacks or publication. A mutex serializes a local state change, not an entire asynchronous operation. Do not assume that passing `prepare` authorizes an indefinitely delayed write.

#### Progress and cancellation invariants

- One logical reader and one serialized writer per binding. Check identity, authority and relevant state again at the last cancellable point before committing a write. An obsolete request must not target a later turn on the same binding. If the protocol cannot establish the required target, do not send speculatively.
- Keep native reads, writes, deadlines, result publication and control requests able to progress independently under bounded backpressure. Blocking the only event pump on a feature that awaits that pump's next reply is a deadlock. A shutdown signal alone does not provide main interruption. Never interleave a control frame into a partially written frame.
- A dropped or timed-out future is not proof of non-delivery or native cancellation. The binding retains correlation and cleanup duties beyond the waiting future. Distinguish definitely not written, possibly written and confirmed by native evidence. For example, a temporary model override must still be reconciled after its initiating future ends; do not release dependent prompts under the wrong model.
- Asynchronous features may overlap only where safe. A running prompt must not block an interrupt or an authorized reply to a reverse request. Two ordinary prompts cannot both take the same foreground slot. The [operation gate](#35-operation-gate) enforces these constraints.

### 3.4 Identities and evidence

| Identity | Lifetime and use |
|---|---|
| Conversation and submission ID | Stable across queue waits, a refused attempt and later ordinary dispatch. Never choose an item by matching text alone. |
| `Binding` | Worker instance and epoch. Check before changing live state. A retired worker may finish its own cleanup, never the replacement's operation. |
| `RunKey` | Worker-issued monotonically increasing binding-local epoch allocated on foreground reservation, before native admission. Publish it with the owning prompt operation; it cannot authorize steering until admission. A qualified successor gets a new epoch, even on the same native session. Never derive it from text, UI state or a storage run ID. |
| `OperationId` | One request attempt on the binding. A later retry or ordinary dispatch has a fresh ID. Preserve the original native steer as the target of withdrawal. |
| Native ID(s) | Private to `C`. Match protocol details such as the Pi message identity or Codex thread, turn and client input before claiming consumption. |
| Durable delivery ID | One delivery attempt in `LiveTranscript`. Not the same as a queue or runtime ID. Do not create a user record on refusal. |

Today `CancelSteer` uses the original operation as the command envelope identity. Give a withdrawal attempt its own operation ID and carry the target steer ID explicitly in the internal command. Keep a bounded link while pending. A withdrawal error completes only that request; it must never reach the generic rejection branch for the original steer. A native fact may settle both linked operations, once each. Preserve the current external client request and confirmation identifiers. No new storage format or serialized client action is required.

#### Internal runtime changes

- Extend local `CommandEnvelope` with a target (`BindingOnly`, `Run(run_key)` or `Prompt(prompt_op)` for pre-admission stop), and a revocable authorization witness for scope-sensitive writes. The endpoint fixes the binding. Add an explicit `CancelSteer { target, authorization }` and typed native control payloads. Preserve separate IDs for each retry, review and confirmation. Keep the external IPC schema unchanged. Check key arithmetic; retire before wrap or key reuse.
- Carry the run key with the owning operation's start/facts, including qualified non-prompt runs. Tag operation-specific progress and terminal evidence by binding, relevant run and operation. For an early interrupt, resolve the exact enclosing prompt; never select the current run at dequeue. No matching native ID yet means retain a bounded pending stop for that same prompt, not an unscoped abort. A prompt still in the ordinary channel can be overtaken: record revocation by prompt ID and reject it on ingress, even if no run exists yet. An interrupt that arrives after settlement cannot attach to the next run.
- Replace the binding-wide steering support/readiness mix with `ReadinessChanged { run, condition, revision }` and `Unavailable { reason, observed_revision }` on the matching attempt. Revisions describe changing prerequisites, not feature presence. Replace the undifferentiated `SteerDeferred` with qualified spontaneous deferral versus confirmed withdrawal, carrying the withdrawal ID and target together for the latter. A review response carries the scope requirement, not an authority grant. Use existing result-specific receipts for success. Classify by typed outcome and stored operation kind before generic runtime failure handling.
- For scope-sensitive writes share a revocation witness, not a stale snapshot of the actor. Use a per-scope atomic sequence with a revoked state. The actor invalidates that scope synchronously; the writer compares and advances the exact expected sequence once per frame. This single atomic transition orders commitment against revocation, not a separate load followed by an unrelated flag write. Revalidate live execution restrictions and native target under the binding lock immediately before advancing the witness. A revoked generation cannot issue a later permit; recovery uses its own narrowly scoped authority. Ordinary accepted queue work remains server-owned across controller changes. Never carry a client callback, native payload or authority token into history or another binding.

### 3.5 Operation gate

Put the deterministic `OperationGate` in `e-agent-kernel`, driven by binding-local state in `e-agent-adapter`. Reserve `(binding, optional run epoch, operation)` and check conflicts under the same short lock as private protocol eligibility. The adapter can narrow, not expand, admission. Each non-cloneable `OpLease<K>` carries a key and owner generation, not an independent copy of the phase. The gate owns one entry throughout the attempt. Prompt admission excludes a second ordinary prompt or route mutation; route mutation and compaction exclude independent top-level mutations and new prompts through authoritative readback/restoration. Steering needs a qualified active run and free steering slot. Withdrawal has its own ID linked to that steer. Authorized reverse replies and interrupt bypass ordinary holds, not identity checks. Incompatibility means correlated `Unavailable` before writing, never a hidden worker queue.

Each frame is revocable until the serialized writer's final check of binding, run, owner, phase, authority, expiry and stop fence. Mark possible effect before starting I/O, without an intervening queue. Revalidate every step of a transaction. A later unwritten step cannot erase a prior possible effect. `Finish<T>` records completion or transfer to the registered binding reducer. Native evidence already received before transfer remains in the same entry. An unexpected drop only signals supervision, never blocks or runs async cleanup. Revoke before releasing a proven non-write. Otherwise transfer outstanding evidence and restoration obligations to the domain reconciler or hold for recovery. No new conflicting use until resolved.

#### Admission and release rules

| Request | Common guard and release point |
|---|---|
| Foreground input, command that may start work, callback input | Require free foreground and no conflicting mutation, stopping, unresolved work or restoration. Reserve before native submission. Transfer to the run owner on admission. Release on qualified run settlement or correlated no-run completion; an input echo alone never frees the turn. |
| Route change, compaction, reload, attach, branch preparation, MCP mutation | One exclusive mutation on a qualified idle binding, including required readback. Do not nest a second top-level lease for a native substep. Permit only owned continuations, review replies and reconciliation required by that workflow. Clear on definitive no-effect, verified completion or restoration, not a failed final step. |
| Steering and withdrawal | One steer per qualified foreground run and one withdrawal per live target. A pending withdrawal does not block the original consumption evidence. A failure of the child attempt never releases the parent. |
| Review, tool or MCP replies | One reserved answer per live pending identity. Match the owning operation and current authorization; permit even during a conflicting top-level operation where required. Invalidate on cancellation or expiry. No stale grant during stop or teardown. |
| Queries, export and private generation | Local snapshot reads need a valid binding. Native reads serialize with conflicting mutations and require idle unless the adapter proves independent correlation and no conflicting effect. Isolated private generation remains bounded and cannot acquire foreground permission. |
| Stop and recovery | Fence new conflicting admissions and revoke unsent frames for that target. Permit only required stop, owned refusal and recovery steps. Do not release on interrupt acknowledgement. Keep independent managed tasks outside this gate. |

For an existing qualified nested control, the exclusive owner may open a bounded substep window. In [Pi manual compaction](../../../../../crates/adapters/e-adapter-pi/src/adapter/compaction.rs), only after the override is captured may the owner accept serialized conversation-model reads/selections where already permitted. Use a child step of the existing lease, not an independent mutation. Close the window on interrupt or finalization, await any admitted selection and restore the latest confirmed conversation route (original baseline if none). No new client permission is implied. Never admit a prompt on compaction end alone.

A conflict not shown is denied unless both operations are read-only and proven independent. Restrict ambiguous no-ID protocols to one compatible in-flight owner. The gate is not the [actor's operations barrier](../../../../../crates/e-server/src/shared_session/actor/operations.rs): the latter coordinates user intent across multiple native requests and storage. A service-level Record can span several leases. Neither side can infer the other's completion by clearing its own state.

#### Lease transition rules

1. The dispatcher reserves the slot and an outcome credit under the binding lock. Before preparing a frame, validate the current private domain again under that lock, bind native correlation and set the deadline. A preparation failure releases only that reservation. Record a binding-local `RestorationObligation` before any step that can leave a partial mutation. Include the owner, expected baseline or readback target, outstanding step IDs, deadline and allowed recovery action. Not every operation requires rollback: a possibly delivered message needs accounting, not an inverse send. Track owner generation separately from frame sequence: a stale lease, timer or receipt cannot advance a later step.
2. `Reserved → Queued` records a revocable frame with a step key and expected evidence. `Queued → PossiblyWritten` occurs at the writer commit point, not the producer's channel send. A revocation that wins first rejects that frame and invalidates its queued key. Never promote a local write receipt to native success. A writer may report after a native response. An older receipt cannot roll back a later step; a transport fault can still invalidate the connection.
3. Distinguish authority to issue the next step from authority to record evidence. Once committed, the reader always records facts immediately. A qualified terminal fact may settle through the gate even before the writer returns. A later `finish` or `handoff` on a terminal key is an idempotent acknowledgement, not a second transition. For nonterminal facts retain minimal typed evidence for the current owner. On transfer, advance owner generation and consume buffered evidence in the same transition. Preserve frame keys and obligations. Reject missing settlement hooks for transferable operations at construction. Only the current generation may advance the workflow. Keep one outstanding step unless the domain explicitly correlates multiple receipts.
4. After partial success, preserve the strongest evidence per step. A model setter followed by a failed effort setter does not mean the original route is intact. Block dependent prompts and reconcile the effective pair. An interrupt followed by a failed review denial still has an outstanding stop and an unresolved review; never repeat the interrupt to repair the denial. A proven non-write applies only to that step. `Settled` publishes once and releases only the satisfied obligations. `Held` records why reconciliation or retirement is needed. A reported `Uncertain` closes that attempt's response, not its outstanding effects. Later evidence may reconcile the original delivery through an identified fact, never a second request reply. Stop and verified cleanup can retire a binding; they cannot manufacture consumption. Keep only bounded completion keys until the relevant native fence. Never reuse native IDs while old replies could match; rotate the binding if uniqueness or retention cannot be guaranteed.
5. Supervise futures by task ID mapped to the entry. Expiry signals cancellation; a bounded grace period uses the remaining existing budget. Revoke the generation and transfer obligations before ending an unresponsive future. Never rely solely on `Drop`, asynchronous destructor work or a best-effort send into a full queue. A supervisor observes task return, panic and cancellation even when no finish token arrives. Use a binding-level recovery hold for untrusted state or impossible transitions. No arbitrary code executes while holding the lock.

### 3.6 Input reduction and control progress

#### Ordered protocol evidence

One reader per binding, including live model and control exchanges. Startup may read exclusively before a single explicit transfer of stream ownership and buffered input to the live driver. Detached probes own separate processes. Never lend an active reader to an RPC future. The adapter codec checks bounded framing, distinguishes response, reverse request and notification namespaces, and provides typed frame keys. Do not assume a reverse request with the same numeric ID as an outstanding outgoing RPC is its response.

1. Decode the next complete frame in stream order outside the lock. The binding's RPC client maintains a bounded `pending_rpc[(session, direction, wire_id)] → (operation key, step, reducer)` installed before commitment, active for replies only after commitment. It can dispatch a method-less [Codex response](../../../../../crates/adapters/e-adapter-codex/src/wire.rs) without consulting a static method table. Validate the exact native identity and expected phase, retain duplicate protection and remove the pending association on resolution or fenced retirement. An unknown response is not eligible for a generic notification route. For unsolicited data choose the registered owner by key and pure discriminators; no ID requires positive protocol evidence of unique ownership, not mere proximity. If a frame contains several facts, the codec defines their order. Preserve private-frame classification even if the original waiter disappeared.
2. Run only bounded synchronous domain reducers in the binding transition. Handlers see a narrow mutable slice and an immutable view of relevant binding facts, not `&mut` access to other domains. A reducer records evidence or proposes a checked transition. One owner per fact; only the gate applies settlement. No I/O, callbacks into the dispatcher, re-locking, task spawning or channel waits here. Resolve dynamic ambiguity before changing state, preserve uncertainty for affected owners and fail closed for unowned reviews. Ignore unrelated traffic only where the protocol permits it.
3. Observers see the same immutable post-owner fact. In stable manifest order they may propose work for their own obligations, never consume the source or settle another feature. Apply their proposals after observation, without recursive dispatch. Example: the run owner qualifies settlement; the steering observer checks its own pending input. The Pi finalized custom message has an **owner**, not just a logging observer. The actor receives only qualified projections. Persist effect order in the bounded outbox before unlocking; then wake waiters and publish. A wake is a hint to inspect retained state, not the evidence itself.

#### Joint settlement

The owner of a native frame is not necessarily the only operation affected. Reduce a possible run end to a `SettlementCandidate`, not a public idle transition. Each interested domain returns bounded effects such as `Require(key, step)`, `Resolve(key, evidence)` and `Project(fact)`. Declarations can reference only the owning run and already linked obligations. The adapter validates native evidence; the gate tracks the resulting dependencies, not protocol names. Merge under the same binding lock. Reject conflicting terminals or cyclic dependencies into recovery. Re-evaluate the candidate on relevant evidence, expiry or cleanup, never by polling. Wait for evidence, **not** for publication of the run end that depends on that evidence.

For [Codex settlement](../../../../../crates/adapters/e-adapter-codex/src/worker.rs), the foreground reducer needs qualified completion, and the linked start, interrupt and steer RPCs must be accounted for. A missing consumption echo is a separate unresolved delivery, not an endless wait for an RPC already acknowledged. For Pi, preserve the distinction between end of a native burst and the owned settlement/idle fence. A pending companion response keeps its own deadline. A missing echo after a discarded main-stop steer must not by itself kill a healthy binding.

Order the resulting batch: retire pending decisions before associated tool terminals, project proven user consumption once before closing its delivery, finish the owned timeline and prompt settlement, then report any residual unresolved steer against its original delivery. Publish readiness last, only if permitted. For a batch spanning multiple runtime events, mark the final sequence and defer actor rescheduling until that sequence has been reduced and durable changes have succeeded. Do not release a dependent prompt on an intermediate idle update. An interrupted batch is unresolved, never implicit success.

#### Protocol-specific gates without driver branches

- **Codex:** apply the [managed launch contract](../../../../specs/runtime-and-adapters.md#interactive-launch-permissions) at thread start or resume and at the turn writer. Use native on-request review for eligible Full access so an explicit escalation reaches native execution or the existing service broker. Keep the broker's revocable one-use decisions separate from thread attestation. A non-interactive profile is not a substitute for that broker.

- **Claude Code:** [model selection](../../../../../crates/adapters/e-adapter-claude/src/models.rs) and [control exchange](../../../../../crates/adapters/e-adapter-claude/src/transport.rs) mix request-ID responses with an optional local setter replay. The route feature reserves the exact session, current setter step and expected model/alias notice before dispatch. Classify the top-level user-shaped local-command replay by its protocol envelope, flags, session and expected notice, consume at most once and never let it admit a prompt, enter history or confirm a model. A stale or ambiguous replay is not evidence. Route `control_response` by request ID, including concurrent interrupt responses. Chain effort configuration and effective settings readback only on the versions that support them; preserve the qualified older-version confirmation path.
- **DSH:** let a feature register a `RequireVerifiedTeardown` dependency. The exact cancelled ACP reply retains prompt/session keys in a pending finalizer. Stop new work, finish native teardown with the supervisor, then deliver the cleanup result to this domain **before sealing the outbox**. Only verified cleanup permits the DSH finalizer to queue `PromptCancelled` followed by the owned terminal and settlement facts, without inventing admission or advertising the retired process as idle. Drain that batch before normal exit. The actor holds cancellation until the correlated evidence and verified exit are both accounted for. Missing proof, a failed finalizer or an undeliverable batch cannot authorize replacement. Shutdown racing a finalizer must not fabricate the receipt; report unresolved delivery separately from cleanup status.
- **Antigravity:** the [current cancel branch](../../../../../crates/adapters/e-adapter-antigravity/src/session.rs) can return `Unsupported` with no foreground prompt. The mandatory interrupt slot instead reports a typed, proven non-write `Unavailable(NoForeground, revision)` with an unresolved-work reason if applicable. This is not an automatic retry trigger. An explicit controller recovery for confirmed detached-only work may retire the binding under the existing service policy. Never equate local retirement with proof of native cancellation.

#### Bounded transport and failure

- **Ingress.** Keep `COMMAND_CAPACITY` for ordinary requests. Issue one bounded, sender-visible submission ticket per reserved envelope before it can become visible to a receiver. The ticket is a transport reference, not a second execution ledger. Add a bounded lane for reverse answers and cancellations and a distinct reserved stop slot per binding through `RuntimeHandle` and `RuntimeEndpoint`. Keep `request_shutdown` independent. Replace raw sender access at dispatch sites with typed submission or reservation methods, including Pi runner, side and child paths. A duplicate stop for the same target may receive an explicit already-pending outcome; never silently overwrite another ID. Full admission is local overload, not `Unsupported`. At the actor, reserve before any durable preparation and retain the permit until dispatch. Do not copy `dispatch_from`'s current check-then-drop pattern. No actor turn waits for worker capacity or a private reply.
- **Progress.** Keep the reader, writer, supervisor and publisher separately schedulable. Bound accepted operations, waiters, frames, correlation entries and bytes by channel credits, existing per-protocol limits and per-domain concurrency. Reserve a stop slot at each hop including the writer and result path. Schedule shutdown and due stops first, then deadline and bounded fair work; continuous reverse requests must not starve reads or timeouts. No fixed ticker. On stop acceptance immediately fence that target, including time spent waiting for native identity. If the foreground frame is already committed but native targeting is not yet possible, install `DeferredStop(prompt_op, run, stop_op, deadline)`. Use the kernel observation budget from acceptance, a bounded target-acquisition stage and `StopClock` for the native stages within the remaining budget. Once a matching ID arrives send the stop at the next frame boundary; if the run already ended, report that rather than targeting its successor. If identity cannot be established in time, invalidate the transport, report uncertainty and verify cleanup. Do not reset budgets on unrelated notifications.
- **Writer.** A single frame writer per connection encodes and checks size before commitment. Prioritize stop, then eligible control replies at frame boundaries. Move the last check into the actual writer, including [Pi's write loop](../../../../../crates/adapters/e-adapter-pi/src/process.rs); no unchecked FIFO after it. A stuck write/flush must be interruptible by teardown and bounded by the applicable I/O and remaining stop deadlines, including an earlier stop arriving mid-write. On partial write, timeout or broken pipe, close the transport, do not append another frame or retry the suffix, and reconcile all potentially written operations. A priority channel cannot guarantee native acceptance on a broken pipe.
- **Publisher.** Use one ordered, bounded outbox with reserved terminal credits for admitted operations. Apply both entry and byte limits before accepting work and cap each receipt by native bounds. Only replace redundant progress; never evict transcript, reviews, terminal evidence or cleanup. Stop admitting normal work before exhaustion. If non-coalescible native traffic cannot be retained, fence the binding, stop accepting further input and retire it conservatively rather than reading forever or blocking control. Preserve accepted evidence for ordered draining within the cleanup budget. A lost sink or undeliverable tail means unresolved effects, not success. The supervisor's join/exit result must reach the owner independently of `events.send` (including the final error send in `spawn_runtime`); the actor observes either normal drain or failure and reconciles any outstanding delivery without replay.
- **Failure.** The process supervisor owns cleanup handles outside replaceable feature and pump tasks. A panic before commitment may fail one request only if isolation and unchanged shared state are proven. A poisoned transition, reader/writer failure or unverified effect fences the binding. Fence producers and resolve or cancel their outstanding writes, close the transport and use the existing bounded native process-tree teardown. Join all tasks, keeping the supervisor-owned finalizer and publisher live through the cleanup-dependent batch above. Return a distinct `CleanupUnconfirmed` if proof is missing. Never detach a writer or return success from a failed join. On process crash or abort use existing durable recovery; no in-memory lease survives it. Main stop is not teardown; only a protocol requiring retirement or failed reconciliation escalates to cleanup.

## 4. Algorithms and rules

### 4.1 Common request path

1. Check controller generation, permissions, binding, workspace, pending decisions, route and current service holds. Do not send probes or infer support from `BackendId`. Keep AfterTurn local until ordinary dispatch is permitted.
2. Classify the operation and reserve bounded command capacity. Allocate an attempt ID, associate it with the queue item or requester, and prepare delivery before a possible write. If capacity is full or closed before dispatch, handle it as a local submission failure, not unsupported. A capacity check that immediately drops the permit does not guarantee later capacity.
3. Submit the existing envelope. Check the worker execution boundary and live policy, resolve the slot, validate native conditions and dispatch. An absent slot or a known temporary hold produces a correlated non-write response; the worker loop survives. Never launch an auxiliary native session to test a slot.
4. Reduce incoming evidence in the actor. Verify binding, attempt, operation kind and expected phase before touching queue, history or a requester. Consume each terminal transition once. A stale duplicate cannot clear the next flight. Preserve fatal transport and cleanup handling separately from ordinary operation failures.
5. Settle delivery and queue ownership before notifying subscribers or dispatching a successor. Never hold a frontend lock while waiting on the worker. A disconnected requester does not cancel server-owned work or transfer a pending confirmation to another controller.

### 4.2 Steering, waiting and bounded retries

A candidate must still be a same-route, ordinary ASAP on an admitted active run with a free transcript slot, no conflicting flight and all service holds clear. This is a scheduling decision. Do not require a Pi/Codex name check or a positive static advertisement. An incompatible route, Record, compaction, cross-agent handoff or ordinary AfterTurn retains its existing scheduling path.

| Evidence for the current attempt | Actor transition | Next permitted action |
|---|---|---|
| Feature still pending or native enqueue acknowledgement | Retain the flight and identity. No consumed record yet. | Wait for evidence, accept withdrawal intent or interrupt. |
| `Unsupported` | Close the non-written attempt, release its flight and hold the same head for this run. | Ordinary dispatch after settlement. No repeated steer on that run for this item. |
| `Unavailable` before write | Close the non-written attempt and remember the relevant readiness revision. | Retry once on genuinely newer matching readiness, or ordinary dispatch after settlement. |
| Native deferral with proven non-delivery | Retire this delivery attempt; keep the existing natural-settlement policy. | Wait for settlement unless explicitly discarded. |
| `Failed` with definitive rejection | Apply existing explicit failure handling for the operation. | Report the reason. Do not silently convert a malformed or denied input into another kind of request. |
| `SteerConsumed(record)` | Commit the matched user input once, retire the flight and project the updated queue. | Continue normal scheduling. |
| Unknown effect after possible write | Preserve unresolved delivery and notify through existing recovery policy. | No automatic retry, ordinary resend or cross-agent replay. |

**Queue projection is not dispatch authority.** Today [submission dispatch](../../../../../crates/e-server/src/shared_session/actor/submissions.rs) uses `clear_only` to choose `Steering` or `Dispatched`, and [scheduler cancellation](../../../../../crates/e-server/src/shared_session/actor/scheduler.rs) excludes `Dispatched`. Merely dropping `clear_only` would make a real Codex withdrawal unreachable. Track the exact `Flight::Steer` independently of display phase. Project `Steering` without a transcript display while classifying the attempt. A qualified operation-specific fact can project committed non-recallable input as `Dispatched` without display, or retain `Steering` when review applies. Never infer consumption from either. Route an explicit `WithdrawAsap` for that live flight to its worker even in the former phase, except for duplicate pending attempts. Never route a `Flight::Prompt` there. Keep `CancelQueuedPrompt` limited to its existing authority; it cannot approve native bulk withdrawal. Preserve [terminal cancellation](../../../../../crates/e-agent/src/shared_frontend.rs) and Desktop's independent queue-presence target. Restore the correct projection after refusal. Only matching consumption creates the transcript display.

Keep the retry gate with the scheduler's pending submission, keyed by binding, enclosing run and submission ID. Capture the native readiness revision at dispatch. Advance it only for a meaningful change of the relevant native precondition, not every status event or repeated identical advertisement. If readiness advanced during the attempt, consume that newer revision once when reducing `Unavailable`. Otherwise wait. If there is no trustworthy wake-up, wait for settlement. Clear the gate on removal, settlement or binding replacement; recheck policy before any new attempt. No timers, polling, permanent per-agent cache or immediate retry on refusal. If settlement wins the race, only ordinary dispatch is eligible after non-delivery is established.

`LiveTranscript::prepare_steer` currently transitions a delivery from `Prepared` to `Uncertain` before sending. Extend the existing `rejection` path so a proven pre-write `Unavailable` can close that exact attempt as rejected, as can `Unsupported`. Do not leave a false recovery prompt for a known non-write. If the storage transition fails, hold through existing recovery; do not release the item for a second write. Keep the submission's original content, route and FIFO position, and use a new delivery ID when actually sent. No synthetic user message or duplicate progress entry.

### 4.3 Withdrawal and interruption

- Resolve a waiting item by ID and queue ownership. A waiting AfterTurn or local ASAP is removed by the server without a worker request. A normal first prompt awaiting echo is not a queued steer. Esc chooses one branch by queue state; an error cannot select a different item or fall through to interrupt.
- For a native steer, request withdrawal of that specific operation. If the action would clear a group, the worker must report the scope **before** any effect. This ends the review request but leaves the native steer outstanding; it is not a support query. A correlated scope already reported for that steer can be used directly. Replace binding-wide `clear_only` as an implementation selector with operation-specific evidence. Do not silently clear unrelated native inputs.
- The actor owns the review: bind the one-use token to the current controller generation, binding, target and ordered affected submission IDs. The review count is for display; count alone cannot authorize the action. On approval revalidate the exact scope and require the worker to recheck its native target before writing. Cancel, stale scope, consumption or takeover must not clear a different set. Preserve AfterTurn. A confirmed native withdrawal may retire only the reviewed entries. A refusal leaves the original steer live; unknown withdrawal is not evidence of non-delivery.
- When consumption wins, preserve the genuine receipt and report that withdrawal was too late. When withdrawal wins, prevent replay and reject duplicate callbacks. If evidence conflicts, preserve diagnostics and existing uncertainty handling rather than claiming both success and cancellation.
- Main stop is a distinct required native operation, never implemented as a sequence of optional withdrawals. Request interruption before waiting for any candidate cleanup, discard pending input even if interruption fails, and retain any evidence needed to finish accounting for native work. A late refusal or deferral must not requeue discarded work. Surface actual interrupt failure. Do not cancel independent children or commands. `StopAll` and worker shutdown remain separate operations.

#### Private request and confirmation lifetime

[The actor](../../../../../crates/e-server/src/shared_session/actor.rs) currently exits the action with a private response or a generic reply. Replace that binary choice with `ReplyNow`, `ReviewNow` or `Pending(key)`; the last sends nothing yet. Reserve a bounded slot **before** dispatch. Key it by connection, controller generation, IPC request ID, binding, run, withdrawal attempt and target. Only one live withdrawal per target. Keep it in actor state, never await a worker reply in the actor turn. The action handler, not an event subscriber, owns the one private response. No new public message or broadcast of tokens.

1. For a native target send the actual withdrawal intent, not a support query. The worker can return `ReviewRequired(scope)` without writing, execute a directly permitted single withdrawal, or refuse. `ReviewRequired` ends this attempt with no effect and returns only the existing `WithdrawalRequired` message. The actor computes the exact ordered ASAP IDs and binds them and the native target to the one-use token. The reviewed group is a service concept; Pi revokes one native ID. A review token cannot authorize another operation, connection or binding.
2. Approval is a fresh request and attempt. Consume the token once and revalidate ownership and scope in the same actor turn. Reserve the approved IDs against dispatch or editing while the effect is pending; new submissions are outside the approved set. Serialize conflicting queue edits/removals against the reservation, except explicit stop. Release the sibling reservation on refusal, consumption or final inconclusive reconciliation; never infer bulk removal from a timeout. Pass the scoped authorization to the worker. Before writer commitment, a changed target, revocation, takeover or stop invalidates it. After commitment, controller loss suppresses the private result but cannot undo the operation. Apply only proven effects to the original IDs; never transfer authority or widen the group.
3. Match `Withdrawn(target, attempt)` separately from `Deferred(target)` and `Consumed(target)`. Apply linked results in one actor reduction and settle the delivery before queue edits. The IPC reply acknowledges **acceptance of the request**, not completed withdrawal. Preserve the [pending-withdrawal stop case](../../../../../crates/e-agent/tests/pi_shared.rs): it waits for the confirmation action's reply before issuing stop while the native peer is withholding the outcome. On the worker's correlated `WithdrawalAccepted` (authorized, target verified, owner installed and cancellation admitted to the revocable writer), send one normal reply without waiting for the native result. Only the initial unconfirmed `WithdrawAsap` can receive `WithdrawalRequired`. An approved action that needs changed scope receives a stale-scope error; a fresh review requires a new unconfirmed request. A channel send alone is insufficient. If refusal or a definitive result arrives first, use it for that single reply. Keep the row pending until evidence. After acceptance surface late failure or uncertainty through the existing queue/notice path, not another reply. On spontaneous deferral keep the item for normal settlement unless discarded; never clear reviewed siblings merely because the phase says cancelling. If consumption wins, publish it once and report too late. A withdrawal refusal restores the original in-flight phase when appropriate. Do not report success just because a channel accepted the request.
4. The actor includes the earliest private response deadline in its existing wake set. Bound the wait for the worker's initial disposition by the operation budget, independently of its native completion deadline. Never await human review while retaining a native request. [Request tracking](../../../../../crates/e-runtime/src/session_client/requests.rs) consumes one response per request ID; on control loss return a stale-request error to a still-connected owner, never a stale review. Preserve [Desktop's separate main-stop slot](../../../../../crates/e-desktop/src/live.rs) in either reply order and the same correlation on remote links. A timeout, stop, ownership loss or retirement closes the live waiter once with the appropriate failure or uncertainty, invalidates outstanding reviews and revokes unsent authority. Disconnected clients have no recipient. Discard stale tokens on scope change, replacement, control loss or expiry. If closing a local dialog sends no action, no mutation occurs. Keep post-commit reconciliation separate from the IPC lifetime. Late facts cannot issue a second reply. A dead requesting connection does not make an uncertain message eligible for replay. Keep the private slot outside [the exclusive operation barrier](../../../../../crates/e-server/src/shared_session/actor/operations.rs) so the actor can still receive stop. The active timer is the minimum of all owner deadlines, not a replacement for the current barrier timeout.
5. If a withdrawal overtakes its target at worker ingress, use the accepted command's reservation, not a lookup by current head. Use the binding-scoped submission ticket keyed by the operation and retained by the sender and envelope. Allow a linked control to reference that ticket before dequeue. Register withdrawal intent against it and wait for that exact target's classification without blocking stop. Remove the ticket on proven non-write, retirement or terminal accounting. An approved withdrawal that atomically revokes an unsent steer can establish targeted non-delivery. Once committed, require the native withdrawal evidence; never reorder a cancellation frame ahead of the target. If the target already settled, reduce against that outcome, not the next steer.

### 4.4 Worked trace

A running conversation owns binding B, submission 17 is ASAP and 18 is AfterTurn. The server submits steer operation 41 for 17. On an adapter without steering, the worker returns `Unsupported(B, 41)` without writing to the CLI. The actor closes only that prepared attempt, keeps 17 ahead of 18 and ignores unrelated progress for retry purposes. When the run settles it issues ordinary input 42 for 17. Only the matching admission commits the user message. If the user removes 17 before settlement, 42 is never sent.

On a worker that admitted 41 instead, withdrawal 42 targets 41. An unsupported withdrawal does not reject 41 or touch 18. A subsequent main stop 43 can interrupt immediately. If consumption evidence for 41 was already in transit, preserve it once. Do not recreate either queue item after stop.

### 4.5 Other operation families

Remove an implementation preflight only together with its operation-specific reduction. Keep [eligibility](../../../../../crates/e-server/src/shared_session/actor/eligibility.rs) checks for service authority and safety. Replace guesses about implementation in `implements`, `Evidence::ready` and guarded action branches; an advertised tool or model never grants access. Backend-specific launch, trust, task admission and native disclosure policy are not interchangeable with implementation lookup.

| Intent and entry point | Service obligation and outcome |
|---|---|
| Prompt, routed submission, handoff | Reserve the head and delivery before possible input. Admission, local/no-run handling and settlement remain distinct. Definitive non-write closes only the matching preparation (including context); no retry as a different route. Never retarget a pending request to a candidate. A failed mandatory handler is not optional fallback. |
| Selection and [Records](../../../../../crates/e-server/src/shared_session/actor/records.rs) | Keep exact route intent, original baseline, body-once and restoration barrier in the actor. The worker owns each correlated native sub-operation. Validate the Record wrapper, reject nesting or non-permitted bodies, retain owner ID through dispatch. A refused selection sends no body; a partial change requires readback or restoration. The actor issues restoration for a temporary Record; the native feature restores its own internal overrides (e.g. compaction), never both for the same mutation. Direct commands retain confirmed native effects. |
| [Controls](../../../../../crates/e-server/src/shared_session/actor/controls.rs) | Replace `backend.compaction()` as dispatch selector and server-side slash synthesis with a typed internal control retaining options. Keep settled, queue, task, reload and option checks. The feature encodes native calls and confirms effect, including state/idle fences. Replace `finish_codex_control` and Pi-specific extra reads with correlated completion or a held result. Only a bare compact with an explicit absent native compact slot, zero writes and a fresh successful local-eligibility check may enter the existing application compaction path. Release the provisional control barrier atomically with entering local policy. Never fall back on busy, invalid options, restricted mode or uncertainty. Do not start a worker just to discover support. |
| [MCP](../../../../../crates/e-server/src/shared_session/actor/mcp.rs) | Keep owner, generation, link, request, size and revision checks. Route get, save, action, reload and continuations separately. Preserve private completion and control hold through native idle where needed. A refused continuation does not finish the original operation. On disconnect notify the owning feature of lost interest: cancel pending Pi input, suppress delivery of committed Codex replies but still reconcile. Do not replay mutations. |
| Approvals, questions, host replies | Require the exact pending identity, controller authorization, current live policy and one-use scope. Reserve a decision before writing. Remove or restore only its own pending projection on evidence; a proven refusal never grants permission or silently consumes a still-valid review. Closing a tool or prompt revokes outstanding answers. A host-tool reply is not a generic approval. |
| [Private generation](../../../../../crates/e-server/src/shared_session/actor/text.rs), ping and catalogs | Limit generation to an authorized, tool-free purpose and live route. Clear only the matching best-effort job on refusal or expiry. Never send a private request as an ordinary prompt. A catalog or heartbeat cannot release a route barrier. |
| Branch, history, export, session management | Preserve source binding and workspace checks, pagination, omission limits and private result owner. A refusal fails only the attempt, without replacing the current session or creating a branch. Keep startup, ephemeral discovery and direct runner requests separate. |
| Callbacks, children and side questions | Keep the service ledger, admission, callback pause/resume and per-worker execution boundaries. Migrate [child submission and interrupt](../../../../../crates/e-server/src/delegation/child.rs) and [side prompts](../../../../../crates/e-server/src/shared_session/actor/btw.rs) to the same keyed ingress. Reject side reviews; do not convert an unrelated child approval error into prompt settlement. Require owned follow-up settlement and any required companion receipt in either order. A pending callback never follows a replacement. A side worker cannot borrow parent reviews, tools or run identity. |

#### Native controls and the private reply

1. `Action::NativeControl` requires a live, attached, settled local binding. Without it, reply with the existing attachment/hold error, perform zero native writes and do not activate, resume or compact a conversation. Detached frontend reload of local settings stays local. Check the service's queue, authority, workspace, task and option constraints before dispatch. Do not use the current DSH-specific `Operation::Control` refusal to prevent an otherwise eligible bare compaction attempt; keep every independent safety restriction.
2. With a live worker reserve the control barrier and one `Pending` private response using the same owner model as withdrawal, keyed by control attempt rather than a steer. Submit one typed action. The worker resolves unsupported, pre-write refusal or accepted execution. `ControlAccepted` acknowledges a qualified native operation, not compaction completion. Reply once on acceptance, or on an earlier definitive disposition. Subsequent failures use the existing control failure/hold projection. A terminal result racing acceptance cannot produce two replies. Never publish acceptance for an absent slot.
3. For **bare compact only**, an absent slot returns `Unsupported` with zero effect. Keep the same actor ownership while changing the provisional barrier to local compaction. Re-evaluate settled local eligibility excluding only that attempt's own barrier. Include live binding and source history watermark, complete-turn minimum, queue, decisions, tasks, callbacks, workspace and active-work checks. If still eligible commit the existing local cutoff, mark the binding for refresh on the next send, then reply once. Return local failure to the requester. Never perform local fallback on an unverified, restricted or already accepted native action. Do not fall back for instructions, route edits or reload.
4. A lost requester cannot transfer a reply or cancel an accepted control. Expire the private waiter separately from the service barrier. If initial disposition is lost, keep the outcome held for reconciliation; a timeout never selects local fallback. On loss of ownership before local commitment, reject any still-unaccepted local action. Continue native reconciliation after disconnect as required. Publish control-pending state through verified settlement or a visible hold; do not wait for human input in an actor turn.

#### Review and interrupt routing

- Keep the service's permission broker and launch-policy registry. For a tool review, send the same keyed `DecideApproval` for manual, automatic, refreshed and child decisions. Replace pre-dispatch `.answer(...)` calls in the actor and child runner. The [Pi permission handler](../../../../../crates/adapters/e-adapter-pi/src/permission.rs) supplies the conversion inside the Pi feature, after binding, attachment, turn, pending tool, ID, scope and current policy validation. A native one-bit reply must not lose its authorization before that point. Reject wrong-kind decisions; never fall back to extension confirmation. Remove the old service-facing conversion once callers migrate.
- For extension confirmation, accept `AnswerConfirmation` only for a live pending **confirmation** with the exact native session and request, then dispatch `ApprovalAnswer`. Preserve the pending review kind when projecting a normalized event; do not infer it from backend name or request text. For questions validate the exact pending question IDs and offered answers, then enforce protocol-specific cardinality and free-text restrictions in the adapter. One-use decision reservation prevents a second answer while the first is pending. Require the existing broker and client validation, even for a manually crafted request.
- Replace the backend list in `can_interrupt_before_echo` with evidence of the sole owned dispatched ordinary prompt awaiting admission, without treating a Record or steer as that prompt. Respect each action's service guards before sending `Prompt(prompt_op)` to the worker. The feature determines whether the target can be interrupted now, must wait for its native identity, or requires a definitive refusal. Do not turn an unanswered prompt into queued input. Preserve Stop All's wider cancellation and steering-settlement policy, not the immediate `StopMain` policy. Internal handoff interruption must not pause application callbacks.

#### Worked example: a model change immediately followed by input

In [the current submission path](../../../../../crates/e-server/src/shared_session/actor/submissions.rs) `prepare_live_model` dispatches `ModelSet` and, on Pi, immediately dispatches `CapturePromptState`. `record_select` also follows the setter with a read. A generic idle-only gate would reject that second command while the setter is in flight. Do not preserve the sequence as two competing top-level leases.

1. The actor reserves the route or Record barrier and submits one operation with the exact requested model and optional effort. `ModelSet` acquires the mutation slot. Its feature owns the ordered setter, any effort step and the readback under that same lease. Pi can issue its owned state read; other adapters can use a qualified setter reply. A response to an unrelated catalog query is not evidence. Authoritative route evidence is a neutral `RouteConfirmed(operation, effective_selection)` result, not an additional generic success. Keep catalog updates for display only.
2. The scheduler holds a later ordinary prompt. A competing direct prompt reaching the binding receives a pre-write `Unavailable(RouteBusy)`; no second queue appears. Eligible reverse replies continue. On exact confirmation, reduce the owned result under the existing actor barrier, persist the intended route when appropriate and only then release the dependent send. A discarded submission is not revived by completion. A partial setter failure leaves the effective route held until reconciliation or verified retirement.
3. `CapturePromptState` remains an independent slot for an actor-requested baseline or follow-up reconciliation, not a generic second half of every setter. After a Record interrupt, the feature serializes the read behind the matching abort fence. Give an authorized read for the held transaction its explicit owner key and allow it through the recovery guard; an arbitrary idle query cannot clear a hold. Baseline selection, body, restoration intent and final release stay with the actor. Worker substeps never replay the body.

### 4.6 Safe cutover

The internal Rust command and handle changes are intentionally source-breaking for workspace callers. Migrate them together; no installed-data, user configuration or public IPC migration. Keep the current service preflights during adapter conversion. Introduce new internal envelopes and their reducers together, with no caller sending a new form to a worker unable to handle it. Switch the writer, feature dispatcher and stop receiver as one unit per adapter. Every intermediate build must service the lane its callers use. For split commits, introduce the reservation API first and switch senders only when **all** receiving pumps drain the new lanes. Never mirror a write into both paths. Keep native implementation opt-outs explicit from the first compiled manifest. Remove temporary wiring at cutover, not a permanent compatibility mode.

Before removing a server preflight, trace its positive, temporary, absent, rejected and ambiguous outcomes through the operation-specific reducer. Preserve service-side validation even when it used to share a branch with a support check. For example [the current error branch](../../../../../crates/e-server/src/shared_session/actor.rs) can turn a refused steer into a failed submission. Do not enable first attempts on non-steering adapters until the new reduction is active. If a native qualification cannot be demonstrated, block cutover of that family and report the gap instead of silently enabling it or inventing a fallback.

## 5. Fixed decisions and discretion

### Migration order

1. Introduce the internal result vocabulary, correlated refusal handling and shared dispatcher. Verify that a refusal cannot fall through to worker termination, parent-turn failure or generic submission rejection.
2. Migrate [Pi](../../../../../crates/adapters/e-adapter-pi/src/session_worker.rs) and [Codex](../../../../../crates/adapters/e-adapter-codex/src/worker.rs) first. Keep Pi's [steering correlation](../../../../../crates/adapters/e-adapter-pi/src/dispatch_worker/steering.rs) and Codex's acknowledgement/echo ordering. Keep immediate Pi enqueue, not a new staging queue.
3. Migrate [Claude Code](../../../../../crates/adapters/e-adapter-claude/src/session.rs), [Cursor](../../../../../crates/adapters/e-adapter-cursor/src/session.rs), [Antigravity](../../../../../crates/adapters/e-adapter-antigravity/src/session.rs) and [DSH](../../../../../crates/adapters/e-adapter-dsh/src/acp.rs). Keep distinct protocol permissions and cancellation evidence. Do not infer identical behavior from shared ACP transport.
4. Enable operation-first scheduling only after all affected workers return the agreed nonfatal refusals and the actor can settle those attempts. Remove superseded implementation gates and per-adapter unsupported boilerplate. Never issue both old and new commands for one request.

### Adding a feature after migration

For a new independent native operation, define the request, the evidence required for success and the meaning of a refusal before adding the handler. Add one typed slot and one common routing arm. Compile all adapters so each must choose a handler or an explicit opt-out. Implement native eligibility and evidence matching in the participating adapters. Add service policy only where the new intent changes queueing, authorization, user feedback or recovery. Verify a positive case and an unsupported case with the same caller. Adding support to a second adapter should require no new server dispatch branch.

Fixed: immutable shared behavior, binding-local cloneable handles, short internal state locks, asynchronous feature workflows, worker-driven I/O, worker-only implementation lookup, explicit slots, correlated disposition, bounded retries and existing user policy. Local discretion: module layout, concrete type names and the object-safe future spelling. No new public plugin API, serialized client command, persistent feature cache, runtime downcast, or blanket rewrite of native process loops.

The operation gate, per-feature registration, serialized evidence reduction, revocable write queue, independent stop admission and verified cleanup are required. Their absence in a current worker is a migration gap, not permission to relax them.

## 6. Verification and documentation impact

Use the [scenario matrix](specs/worker-dispatch.md#acceptance-scenarios) and [execution plan](tasks.md). Check both sides of the boundary: native write counts and identities, plus observable queue, history, errors and recovery. A green build alone cannot establish native safety. Recheck affected [agent admission](../../../../specs/agent-admission.md) rows. Report unavailable native environments separately from fixture results.

At delivery update [architecture](../../../../architecture.md) and [runtime and adapters](../../../../specs/runtime-and-adapters.md), especially the sentence assigning adapter-support checks to the shared actor. Preserve the existing service authorization and queue contracts. No README, keymap, storage migration or new ADR is planned. Do not publish target behavior as a current fact during design.
