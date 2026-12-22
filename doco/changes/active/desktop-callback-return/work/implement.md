# Implementation

## Baseline and goals
`Update::ChildSettled` currently serves both frontends. The Desktop strips and transcript need a second boundary: when the settled work is actually admitted to the parent's conversation.

## Overall approach
Retain terminal settlement and add Desktop's pending-return state to task snapshots and settlement. A separate sequenced callback update moves the batch into the conversation; clearing an abandoned return sends no result row.

## APIs and data model
The actor owns all task IDs and ephemeral presentation state. Store the finish timestamp in the pending presentation state. Build previews from the same reserved ledger rows, even if their worker join has not yet reached the actor. A controller can atomically retire and dismiss a still-pending delivery on its owning binding. Reuse the ledger's dismissal timestamp, retaining the task outcome and artifacts. Strip private paths, labels and summaries in the visitor projection as before. Update the IPC and LAN application versions because older peers cannot read the new update.

## Algorithms and rules
Pi's private native custom `message_start` carries the lead task and receipt. Check it against the outstanding offer on its owning worker. MCP follow-ups use the owned operation's native prompt admission. Dispatch rejection, expiry, stop, binding retirement and failed workers clear pending displays even if no callback was admitted. Replacement snapshots carry the unsettled task displays; admitted result rows are live-only and replay does not produce unread activity.

Desktop batches the strip update with the correlated transcript edit and measures the previous painted strip row and the new visible result row. Animate within the owning transcript clip while following the tail. Switch immediately when either endpoint is not visible.

## Fixed decisions and discretion
Evidence never changes callback contents, scheduling, durable receipt or settlement logic. Typography and timing details are local Desktop choices inside the approved presentation contract.

## Verification and documentation impact
Exercise the real Pi companion against an isolated inference endpoint and the existing session gates. Inspect intermediate hidden desktop frames in addition to the settled scene. Update the current runtime and Desktop presentation contracts.
