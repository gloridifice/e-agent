# Session lifecycle behavior under refactoring

## Scope and current contracts
Target for this change only. Preserve [runtime and adapters](../../../../../specs/runtime-and-adapters.md), [interaction and sessions](../../../../../specs/interaction-and-sessions.md) and [presentation](../../../../../specs/presentation.md). No new authority or public command. The independent machines describe overlapping work, not mutually exclusive states of the whole session.

## Requirements
Each transition has one owner. Correlate input and native evidence with the current identities. Distinguish intent, admission, dispatch, consumption and settlement. Derive interaction policy independently from activity display, local preview placement, service shutdown eligibility and permission to execute a native request. On a hold, identify the governing condition and event that permits reconsideration. No polling or repeated effect merely because a snapshot is re-read.

## Boundaries, errors and compatibility
Existing controller, task, transport, storage and adapter boundaries apply. A local UI indication is not permission. No new wire variant, version bump, database migration or persisted type identity. No synthetic terminal event, retry after ambiguous delivery, removal of a genuine guard or blanket requirement that all tasks end before another input. Preserve hot-path bounds and existing deadline sources.

## Acceptance scenarios
1. **Idle while work remains.** Start a background command, allow the parent to settle, then send another ordinary message on a ready, unchanged route before the command returns. Desktop offers Send, not working shortcuts. The command continues; the new message enters once without waiting solely for the command. Pending local preview or a waiting row alone does not change the mode. When a real refresh or delivery barrier holds the entry, keep it visible, then dispatch only when eligible. No duplicate after a late callback.
2. **Active input.** During a running turn request Asap and AfterTurn. Preserve priority and FIFO within class, adapter-dependent steering and wait semantics. During live compaction force new ordinary requests to AfterTurn, including remapped keys; do not release on compaction end alone. History replay is not live compaction. Preserve Bot inline receipts and ordinary waiting previews.
3. **Races and rejection.** Vary the order of withdrawal and consumption, refusal and retry readiness, stop and late completion. A discarded, failed or uncertain submission cannot silently retry. Preserve rejection/draft behavior, Pi confirmation windows, cancellation distinctions and late-echo identity. Enqueue is not consumption.
4. **Turn and binding.** Check local-only input, qualified run finish/idle/receipt, start failure, route changes, Record restoration and recovery after lost links. Old attempts, stale controller replies and unconfirmed cleanup cannot settle a replacement. Only verified evidence releases fences. Reattach from a current snapshot without resending a draft.
5. **Independent callbacks.** Exercise queued user input alongside grouped child results, command completion or watch delivery. Preserve callback correlation, pause/resume after interruption, stop versus Stop All and pending result disposition. Repeated observations must not create a second wake or conceal outstanding work from shutdown checks.
6. **Surface parity.** Check Desktop hints, shortcuts and actions together, routed terminal input, local-only terminal paths and mobile controller/visitor limits. Verify spectator, blocked decision, route selection and recovery behavior. Compare the same facts across clients without assuming identical UI affordances. Preserve wire and storage compatibility.

## Current-document impact
Update the architecture's ownership and data flow after delivery. Only synchronize changes to documented contracts actually approved and verified; these scenarios do not replace current specs.
