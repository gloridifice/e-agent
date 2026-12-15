# Conversation authority, admission and settlement

## Scope and current contracts

Target for `e-server` and the normalized evidence it receives. Preserve [runtime and adapter contracts](../../../../../specs/runtime-and-adapters.md), [prompt queues](../../../../../specs/interaction-and-sessions.md#prompt-queues), [worktrees](../../../../../specs/interaction-and-sessions.md#git-worktrees) and [task delivery](../../../../../specs/configuration-and-storage.md#application-task-ledger). This is an ownership change, not a new scheduling policy.

## Requirements

- One actor serializes changes for a conversation. A prepared candidate is not a second committed binding. Only the actor commits the candidate, authorizes dispatch, changes control or releases the lease. Delegated children retain their separate ownership.
- Each piece of mutable protocol state has one writer. Subscription state owns the replay suffix and control generation; the scheduler owns ordered submissions and dispatch identities; binding state owns current and candidate resources; operation state owns barriers and deadlines; task state owns child decisions, delivery and receipts; recording owns durable transitions and history coverage.
- Operation eligibility is computed from normalized facts with typed reasons. Implementation support is an upper bound. Negotiated evidence can narrow it, and current conditions can temporarily block a supported action. Neither a catalog entry nor a display label grants permission. The server rechecks before committing a change that waited on external work.
- Preserve the distinct conditions for accepting a submission, dispatching it, switching agents, switching worktrees, restoring a Record, reloading, delivering a task result and shutting down. An operation may advance its own barrier without releasing unrelated work. A live child can outlast a qualified agent switch; a worktree change still requires the task ledger guard.
- Preserve bounded queues, backpressure, monotonic deadlines, fair progression and shutdown independent of ordinary traffic. Storage confirmation precedes publication of a durable outcome. A held or unconfirmed operation is not completed by a deadline or by silence.

## Boundaries, errors and compatibility

Keep adapter-specific launch, authentication, translation, native ID correlation and process cleanup in their owners. Do not make a backend import another backend or session policy. Keep existing permission and experiment gates. No capability inferred from a provider name may substitute for binding evidence. No string parsing of user-visible status to decide settlement. Results of retired operations cannot advance a new owner, even when a native ID is reused.

## Acceptance scenarios

### S1. Control and replay

Race two takeovers from the same generation, then stall the winner's reader. Only one wins the race. Evicting a slow peer does not stall a healthy peer, duplicate broadcasts or leave a phantom controller. A stale shell release cannot clear a newer hold. Mid-turn attach and last-detach reconnect preserve pending decisions without replaying private replies.

### S2. Queue and operation barriers

Mix ASAP and AfterTurn sends, edit an unchanged waiting entry, race an edit against dispatch, and cancel while a candidate is preparing. Preserve ordering, captured routes and compare-and-replace semantics. Exercise compaction, a temporary Record and MCP operations. The owning operation can reconcile, but dependent dispatch and idle shutdown remain held until their own conditions are met.

### S3. Handoff and recovery

Prepare a destination, then fail readiness, cancel, or change the source reservation before commit. The source remains authoritative and the candidate sends nothing. On success, retire the old worker before dispatch, ignore late parent events and retain eligible child status. Lose a worker after possible admission: only the authorized new confirmation may resume unsent work on a fresh binding. No attempted input is retried.

### S4. Provider evidence

Run the qualified and missing-evidence cases for each supported backend. Pi needs the matching echo or confirmed no-run path and its idle fence. Codex steering requires both correlated pieces in either order. An Antigravity prompt reply with outstanding background work is not settlement. DSH WebSocket admission alone cannot unlock another send. Exercise disabled experimental paths and unavailable capabilities; no fallback may silently enable them.

### S5. Tasks and shutdown

Deliver a Pi result receipt before and after follow-up settlement. Neither event alone consumes it, and an active follow-up has no receipt timeout. Drop the last frontend with delivery pending, then settle and race a new attach against shutdown. No premature exit, duplicate result or leaked lease is allowed. Verify the independent-session startup reply does not transfer continuing control to the launching parent.

## Current-document impact

After delivery, describe actor ownership and capability evaluation in [architecture](../../../../../architecture.md) and the runtime contract. Preserve all provider-specific evidence requirements and the production dependency gate.
