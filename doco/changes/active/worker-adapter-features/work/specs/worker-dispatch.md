# Worker-owned native dispatch

## Scope and current contracts
Target change to the division of responsibility in [runtime and adapters](../../../../../specs/runtime-and-adapters.md). Preserve the [interaction and queue contract](../../../../../specs/interaction-and-sessions.md). This target does not grant permission to use an operation or qualify a new backend.

## Requirements
The server decides intent, authority, scheduling and recovery. It must not inspect a feature table, ask a separate support question, or choose a native implementation by agent name. The worker must check support and live native preconditions at execution time. No support probe may start a native session. Keep independent policy and safety checks on both sides.

Every requested operation must have a correlated disposition. Channel acceptance and native request acknowledgement alone are not successful delivery. A pending operation must not prevent the worker from processing interruption, shutdown or incoming native evidence.

## Boundaries, errors and compatibility
Unsupported means the handler is absent. Unavailable means it exists but current conditions prevent dispatch. Both guarantee no native effect for this attempt. A definitive failure carries a reason; an unknown effect is uncertain, not a definitive refusal. Preserve the distinction across handoff, timeout and worker loss. Forward actionable failures through existing client feedback without exposing internal feature types or changing the storage format.

## Acceptance scenarios
1. **Registration and isolation.** An omitted required handler or optional slot fails compilation. Two workers sharing a table can run concurrently; cancelling one request cannot affect the other worker's native state.
2. **Steering refused.** With an active turn and a matching route, an absent handler causes no native write. Keep the same queued message for normal dispatch after settlement. For a temporary hold, repeated unrelated updates cause no additional attempts. Revised readiness can release the hold. Neither case duplicates the message or lets a later message overtake it.
3. **Withdrawal and interruption.** An adapter can steer but not withdraw. An explicit withdrawal reports that limitation without touching another item. Preserve existing scope confirmation for batch withdrawal. A separate main stop still interrupts and discards pending input while a withdrawal is unresolved, without cancelling managed children or background work.
4. **Evidence races.** A native echo and acknowledgement in either order produce one delivery. Loss of confirmation after a possible write does not resubmit the input. Late evidence from an old binding cannot complete an operation on its replacement. A late operation failure does not kill an otherwise healthy worker.
5. **Authority and compatibility.** A blocked controller action never reaches native I/O even when implemented. A worker cannot use a capability advertisement to bypass native restrictions. Ordinary input, interruption and existing supported and unsupported controls retain their visible outcomes across all six adapters.

## Current-document impact
On delivery, update [architecture](../../../../../architecture.md) and the runtime contract to distinguish service policy from worker support checks. Keep existing interaction behavior and its owning specification unchanged unless an actual approved contract change requires synchronization.
