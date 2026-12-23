# Worker-owned native dispatch

## Scope and current contracts

This target changes who determines whether a native behavior exists. The [runtime contract](../../../../../specs/runtime-and-adapters.md) currently assigns the shared actor a check against adapter support, binding evidence and service holds. Move the **implementation check** into the worker. Retain service eligibility and native safety checks. Preserve the [interaction and queue contract](../../../../../specs/interaction-and-sessions.md) and the [agent admission gate](../../../../../specs/agent-admission.md). This proposal neither qualifies a new agent nor grants a new operation.

## Requirements

### R1. Implementation ownership

Each adapter MUST supply ordinary prompt and interruption behavior and explicitly implement or decline every optional native operation. Required operations cannot be represented by a missing slot. Steering and withdrawal are independent choices in the direction that matters: an adapter may steer without being able to withdraw. A missing optional implementation MUST NOT require a native call, close the worker or invalidate an unrelated request. Adding any independent slot, even an optional one, MUST break compilation of each incomplete manifest. Adding an implementation of an existing slot with existing protocol primitives MUST be possible within the target adapter's feature, registration, private state and tests. No support list maintained by a second subsystem.

Workers of the same adapter may share immutable behavior. A request, native identity, controller decision, timer or pending cancellation in one session MUST NOT influence another. Replacing a binding MUST leave the conversation owner usable without giving it a concrete adapter type.

### R2. Request and evidence

The server decides which operation expresses the user's intent. It MUST NOT inspect a feature table, ask a support question before the operation, or select a handler by agent name. It MUST check authority, binding ownership, queue policy and outstanding service holds. An unsupported operation must still be rejected if a caller bypasses frontend visibility checks.

For the same authorized tool decision the actor MUST issue a keyed intent, not select a different request shape by backend. Native encoding belongs in the worker. An extension confirmation is a different intent and requires its own pending identity. Before echo, dispatch an eligible interrupt against the exact ordinary prompt, not a backend allowlist or the next run.

The worker MUST check live native prerequisites at execution time. A successful channel send, RPC acknowledgement or native enqueue is not sufficient evidence of consumption. Progress, review, completion and errors MUST be attributable to the correct binding and attempt. Unsolicited events MUST NOT complete an unrelated request. If the worker is lost before a definitive reply, apply existing recovery rules rather than assuming non-delivery.

### R3. Results and user feedback

| Result | Guarantee | Consequence |
|---|---|---|
| Success | Operation-specific success evidence exists. | Apply that effect once. Do not manufacture a second terminal event. |
| Unsupported | This worker has no implementation for the requested action; it did not perform it. | Explain an explicit action's refusal. For opportunistic steering, retain the message for ordinary dispatch. |
| Unavailable | An implementation exists but a live precondition prevented this attempt before any native effect. | Explain an explicit action's hold. Automatic steering waits for relevant new evidence or settlement. |
| Failed | The operation definitively failed with a reason. | Use the operation's existing failure path. Do not retry an invalid or unauthorized request as another kind of operation. |
| Uncertain | The native effect cannot be established. | Preserve the unresolved outcome. Never automatically replay a possibly delivered message or claim it was withdrawn. |

These are outcomes of a specific request. Pending work and requests for confirmation are intermediate states of the business action. A private review ends its own request; approval uses a new request ID. An acceptance receipt for an asynchronous control ends the request, not the control barrier. A withdrawal refusal is a result about the withdrawal, not about delivery of the targeted steer. Native process failure, failed cleanup and an ordinary unsupported operation must remain distinguishable.

### R4. Queue and stopping

A waiting AfterTurn or local ASAP item is owned by the server. Removing it MUST NOT depend on worker features. If steering is refused before delivery, the same submission keeps its position and content until dispatched or removed. A refused attempt MUST NOT produce a transcript message. Repeated progress events MUST NOT create retries without a relevant change. A discarded message MUST NOT return after an acknowledgement, refusal or reconnection.

An explicit withdrawal applies to the selected item. A request has at most one private reply to its original connection: a review, an acknowledgement or an error. Confirmation is a new request. Acknowledgement of an accepted withdrawal must not wait on a withheld native outcome and MUST NOT remove the pending item or claim native success. A committed effect still requires accounting after disconnect; a replacement controller never inherits a token. An action clearing a group requires confirmation of that exact scope before mutation. Desktop Esc selects the newest queued ASAP, otherwise the newest AfterTurn, otherwise interruption. Once selected, failure or cancelled confirmation ends the action. Ordinary initial input waiting for native echo is not queued steering. Main stop MUST remain independent of withdrawal, clear both queue classes and leave managed children and background commands alone. It must not wait for native withdrawal or candidate cleanup before requesting interruption. Stop All and process shutdown remain distinct.

### R5. Asynchronous progress and state ownership

A feature can await native evidence and run a multi-step protocol without monopolizing the worker or the binding's mutable state. No state lock may span a wait or external I/O. Native input has one reader; concurrent features must not compete to read each other's responses. Commands and notifications that lack a request ID still require protocol-specific ownership evidence.

Waiting for a model response must not prevent interruption, reverse approval requests, incoming events, deadlines or shutdown. This does not authorize arbitrary concurrency. At most one ordinary prompt may occupy the same foreground slot. A command delayed before transmission must not reach a different run or act on authority that has already been withdrawn. After a possible write, losing a waiter must not erase pending evidence, reporting or restoration duties.

### R6. Ownership and fault containment

A single transition must check shared conflicts and reserve the right to proceed. Private protocol checks may narrow that right. Native evidence must be associated with the correct attempt before any waiter resumes. Matching a generic frame type, a previous session's ID, text alone or the first registered listener is insufficient. A lifecycle fact may inform several operations; only the authorized owner may settle each one. Timed-out, dropped and transferred owners cannot settle again. Every pending obligation must be bounded, recoverable or explicitly held.

Main interruption must have reserved admission even under simultaneous ordinary input, reverse-request and publication pressure. Worker shutdown remains independently signalled. A partial write, blocked pipe, failed task or lost event receiver must either preserve ownership and progress or stop the affected binding with a visible, conservative outcome. No success inferred from timeout, a dead task or local process exit. A healthy worker may survive a benign refusal; an untrusted state must never be reused.

## Boundaries, errors and compatibility

- Do not use command availability as authority. Retain controller generation, route, trust, read-only, approval, review identity and cleanup checks. Do not reinterpret a permission denial as a reason to retry after settlement.
- No provider credential, private payload, native object or handler type crosses into a client error. Keep negotiated facts needed by existing clients. No new client feature-discovery round trip, public action shape or storage migration.
- Stay bounded during an unresponsive native call. Input dispatch, incoming evidence, interruption, deadlines and shutdown must remain serviceable. A full local channel is not proof of missing support; a native timeout is not proof of cancellation.
- Preserve lazy activation, native process reuse, handoff fences, Record restoration and existing worker cleanup guarantees. No probe for this feature system may create or resume a conversation.

## Acceptance scenarios

The verification owner should observe both sides of each request. Check the action and submission IDs, native write count and final client-visible state. A fixture can establish event ordering; it cannot certify an installed CLI or a mouse interaction.

| ID | Given and action | Required evidence |
|---|---|---|
| S01 | Omit a required handler, omit an optional field, or bind the wrong context during development. | Each invalid table fails to build. A complete table with an explicit unsupported slot builds. No permanent broken fixture is required. |
| S02 | Run two sessions with one shared behavior table. Withdraw in A while B receives a native echo. | Only A's request is cancelled. B records its own input exactly once. Both loops continue. |
| S03 | Queue ASAP A then AfterTurn B during a running turn on an adapter without steering. Send unrelated progress, then settle. | One initial steering request to the worker, zero native steering writes, no duplicate request on progress. Ordinary A then B, each recorded once, no false recovery prompt. |
| S04 | The native turn is not ready. Repeat the same readiness fact, then supply a newly qualified turn identity. Repeat with the new fact arriving before the refusal. | No busy loop. At most one new attempt for the meaningful transition. No lost wake-up. If the run already settled, send ordinary input instead. |
| S05 | Remove the waiting head after a definitive non-write, then settle. Separately remove a non-tail AfterTurn while another ASAP is in flight. | Removed entries never execute. Unrelated entries retain order. A server-owned removal generates no native cancellation. |
| S06 | Select a real in-flight ASAP on a worker that cannot withdraw; keep an AfterTurn queued. Press Esc. | Explain the failed withdrawal. No fallback to AfterTurn or interruption, no false rejection of the original input. Its genuine consumption still records once. |
| S07 | Request a group withdrawal. Cancel once, then change the target set to equally many different IDs before confirming. Finally confirm a fresh review. | No mutation before approval. Cancel and stale confirmation have no effect. Fresh approval removes only the approved ASAP set. AfterTurn remains. Takeover cannot reuse an old token. |
| S08 | Deliver consumption just before withdrawal confirmation, then reverse the order in a separate case. Lose the withdrawal reply in a third case. | Report the actual winner. No false success, no duplicate message, no automatic replay on uncertainty. |
| S09 | With ASAP and AfterTurn, stop the main run during dispatch, withdrawal and a held refusal. Include a child and a background command. | Request interruption without waiting for those operations. Queue disappears, no late resurrection, independent tasks survive. A new send works after settlement. Separate Stop All still follows its wider contract. |
| S10 | Start an ordinary DSH input and press Esc before native echo with no queued items. | The interrupt path is selected, not withdrawal of the initial prompt. No “No matching cancellable submission” error. |
| S11 | Reorder native acknowledgement and echo; duplicate one receipt. In a separate run lose the worker after a possible write. | One accepted input for each proven consumption. No automatic resend after a possible write. Preserve existing recovery notice and held state when required. |
| S12 | Replace the binding and deliver a late old reply. Submit a blocked controller action on the replacement. | No old event changes the replacement queue, no old hold blocks the new run, and no native write for the blocked action. |
| S13 | Exercise a supported and an intentionally unavailable operation on every adapter, then submit a permitted prompt. | Existing feedback and restrictions remain. Ordinary refusal does not kill the worker. No extra startup or support probe. |
| S14 | Saturate local input dispatch or delay native completion while requesting stop or shutdown. | Report local overload distinctly. Continue draining evidence and applying deadlines; no waiting for the pending model answer to service stop. Do not claim unverified cleanup. |
| S15 | Suspend an asynchronous feature awaiting native evidence. Deliver a reverse approval request and an unrelated notification before the original reply. | The worker processes both without waiting for the feature. Each reply reaches only its owner. No state guard spans the wait. |
| S16 | Delay a write after preparation. Replace the active turn on the same binding or revoke authorization before the write can commit. | No stale frame reaches the new turn. A late completion cannot change replacement state. |
| S17 | Drop the waiting future after a possible native write, including after a temporary model switch. | Preserve ownership and uncertainty until reconciled. Restore or hold dependent work; no silent resend or prompt under an unintended model. |
| S18 | Add a new optional slot to the common manifest, then enable an existing slot on a second adapter using existing wire primitives. Register overlapping event owners and duplicate lifecycle hooks separately. | All incomplete manifests fail to compile. The second diff stays adapter-local. Invalid static graphs fail before native startup. Dynamic ambiguity causes no double consumption or silent projection of private frames. |
| S19 | Race a prompt against a model transaction. Inject a reverse approval during readback, then fail a later step after a successful setter. | No admission gap, deadlock or dependent prompt using an unverified route. Retain partial-effect recovery until restored or reconciled. |
| S20 | Deliver native evidence before a writer receipt, before lease transfer and after caller cancellation. Interleave a method-less RPC response and reverse request with identical IDs. End a run with two linked receipts outstanding, then split or interrupt the output batch. | Exactly one correlated reduction per effect. Recovery and timer ownership survive transfer. No release of a new operation by an old owner, stale deadline, duplicate receipt or intermediate idle projection. A broken batch leaves dependent work held. |
| S21 | Stop while the ordinary prompt is still queued in the worker, before native ID assignment, during a partial frame, and during simultaneous command, control and event saturation. | No later write of a revoked prompt. No interrupt of a successor. Bounded stop attempt or explicit failure, independent shutdown, no interleaved bytes. Recover or verify teardown without waiting for a full output channel. |
| S22 | Panic a feature before and after commitment; also fail the reader or reducer and close the event sink. | Fail only a provably isolated non-write if state is trustworthy. Otherwise fence the binding, retain uncertainty and verify cleanup. Cleanup failure stays visible independently of ordinary event delivery. |
| S23 | Disconnect, transfer control, stop, time out or replace a binding during a withdrawal review or pending native confirmation. Include spontaneous deferral and newly queued siblings. | One private response per still-connected request. Allow stop both before the reply and after acceptance but before native outcome. No token transfer, speculative clearing, duplicate replies or replay. Reconcile committed effects against only the original authorized IDs. |
| S24 | Exercise bare compaction detached, on an attached worker with no handler, with a failing local cutoff, a restricted implementation, options, a native refusal and a lost reply. Disconnect after acceptance. Repeat explicit controls, review continuations and private jobs. | No detached launch. Only eligible bare absence enters local policy. Reply once with native acceptance or the local outcome, including failure. Keep accepted controls through settlement across disconnect. No fallback on ambiguity, support probes or slash text sent as a prompt. |
| S25 | Execute the [native evidence checks](native-evidence.md) including real launch profiles and the existing admission checklist. | Record the evidence and remaining gaps for all six. No inferred support or removal of a restriction because a fixture accepted a command. |

## Current-document impact

On delivery, update [architecture](../../../../../architecture.md) and the runtime contract to distinguish service policy from worker support checks. Retain the existing user interaction contract. Do not promote implementation examples or development-only failure probes into permanent public requirements.
