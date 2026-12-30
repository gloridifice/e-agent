# Conversation-owned callback delivery

## Scope and current contracts

Target contract for ordinary shared conversations. Today [delegation](../../../../../specs/runtime-and-adapters.md#background-delegation), [commands](../../../../../specs/runtime-and-adapters.md#session-callbacks-and-standalone-launches) and [watches](../../../../../specs/runtime-and-adapters.md#cross-session-observation) return to the original endpoint. [Recovery](../../../../../specs/runtime-and-adapters.md#shared-session-ipc) and the [task ledger](../../../../../specs/configuration-and-storage.md#application-task-ledger) deliberately exclude those returns on replacement or reopen. Replace that restriction **only for proven unsent data**. Existing native settlement, controller, privacy and execution rules otherwise apply.

## Requirements

### Lifetime and delivery

| Event | Required behavior |
| --- | --- |
| Unknown event, failed projection, slow consumer, native retry, long turn or child failure | Not parent loss. Keep eligible delivery running. Where a required receipt or durable write is missing, hold only dependent actions, keep observing and reconcile. A display error cannot retire a result. |
| The adapter is recovering a lost link to the same parent | Pause new offers to that binding. Keep the original claims, receipt identities, decisions, user pause, queue and independently running producers. Collect completions without waking a model. Do not transfer or release a claim on disconnect. |
| Same work confirmed after repair | Apply matching evidence exactly once, including an end observed during the gap. Resume the normal scheduler only when eligible, respecting earlier pauses and queue priority. Do not bundle solely because of recovery, require a new user message, or replay an attempt. |
| A parent turn definitively fails, the binding is finally lost, or an unresolved outcome requires a new direct send | Hold automatic returns before the next scheduling pass. Keep independent work and proven unsent results, including later completions. Automatic cleanup of a lost parent is not Stop All. A failed turn alone need not retire the process. |
| A child needs review during recovery | The current controller can answer the exact child request or cancel that child without reviving the parent. An unresolved review still has its normal safety barriers. A running child alone is neither unverified parent cleanup nor a barrier to recovery input. |
| The controller sends a new ordinary message after the hold, including an attachment send | Deliver all eligible results ready at the send cutoff with that message. Do not wait for unfinished work. Enqueue, reconnect, selecting an Agent, Resume, a Record, an approval and an automatic submission cannot substitute for this message. |
| The user switches Agents in this conversation | Only eligible, proven unsent data follows the user's send to the committed destination. The destination makes a fresh claim; later completions use its normal scheduling after user admission. Never transfer an old offer, receipt, pending decision or tool authority. A failed candidate receives nothing. No transfers to a branch, clone, independent conversation or another project. |
| A result arrives after the cutoff | Keep it pending until the input is admitted; then use normal eligible Steering or idle delivery. If recovery fails, hold it for the next direct send. |
| The actor closes or the service restarts | Rebuild pending returns from durable evidence, without a launch. Wait for a direct ordinary message. Never reconstruct a live worker, command, watch receiver, old queue or permission grant. |

### One input, separate facts

The destination's first model request must contain the actual user instruction and every eligible settled result at the cutoff, each identified by source type and task ID. Include confirmed failures and cancellations that normally report back. Do not inject a directive to continue the old task. For example, “Only summarize; do not edit” remains the instruction even if a child recommends further work. Escape payload delimiters. The input has ordinary user-turn authority only.

Keep pending rows visible and individually discardable until reserved. On correlated native admission, show the original user message and distinct return groups once, in stable order, both live and in history. Do not duplicate the combined payload in the composer, queue, user echo, copy, title, exported history, future application handoff or diagnostics. A combined user turn is not a silent callback. Preserve frontend-specific task markers, child reviews and LAN redaction.

## Boundaries, errors and compatibility

- Only results are portable. A Pi command remains native Bash: keep confirmed output and logs, never restart it elsewhere. Loss of its execution channel without terminal proof is uncertain, not a made-up cancellation. Keep a live watch pinned to its original interval while the actor owns it. A captured notification about an uncertain target is valid; an expired receiver is not. A watch still requires a live local controller. Skip unauthorized rows without disclosing them or blocking eligible rows; keep them for a later eligible send.
- Distinguish confirmed producer completion from evidence of delivery. A claim survives an observer replacement on the same live binding. For a new destination or recovery bundle, require evidence that the payload was never submitted. A refused Steering offer may qualify for another offer under the existing same-binding rule, not for transfer. Missing display, timeout, link loss, a restored idle label or lack of a receipt cannot prove a non-send. If the original attempt ends unresolved, retain it as `Unreconciled`, not a new offer. Keep the existing receipt and settlement rules per mode.
- A discard wins only before reservation. Stop All and confirmed Force End suppress outstanding and late returns without claiming native consumption. Stopping only the main turn preserves work and the normal pause contract; Resume cannot bypass an error hold. A real cleanup failure must remain visible. No decision, authority or receipt is inferred from an ID, a result, elapsed time or client acknowledgement.
- Do not partially send an oversized combination or silently omit eligible results. If normal history reduction cannot make it fit, keep input unsent and results pending, and explain how to shorten the message or inspect and discard returns. After possible native handoff, absent evidence means no automatic retry, including on restart.
- Private Bot results, Bot-specific watch and assigned-brief policies retain their separate authority and retirement rules. Never place them in the ordinary inbox. No change to provider-native tools or independent-session acknowledgement.

## Acceptance scenarios

### A. Parent loss with live work

Start two children, queue one result and cause a verified parent exit or exhaust all three same-work recovery attempts while the other child is working. Confirm no cancellation signal reaches the independent child. Reattach a frontend, handle the child's review and let it finish. Both results wait without inference, including after Resume. Repeat with a confirmed failed parent turn and with genuine cleanup uncertainty. A child alone must not cause the cleanup warning. In a second run, send before the child finishes: the parent proceeds and the late return arrives once.

### B. One turn across Agents

Fail a Codex parent, then send “Only summarize” to Pi in the same conversation. Inspect the first native request, not just the UI: one ordinary input, all ready IDs exactly once, user instruction intact, no auxiliary inference. Check order with previously queued messages, an edited recovery send, a cancellation and a completion racing dispatch. Repeat a healthy voluntary handoff with a child that finishes on the new binding. A failed route or a stale endpoint cannot take the result.

### C. Mixed producers and restart

Queue a delegation, a completed nonzero Pi command and a fired watch. Close and reopen, including a full service restart. Verify no automatic send, restored pending rows, original IDs and one combined local send. Reopen again: none reappear. Also lose a running command and an unfired watch; neither produces a fabricated result or starts again. Check local-only watch gating with a visitor, escaped payloads, no inherited tools and no return in a fork or private Bot input.

### D. Evidence and stop races

Exercise proven local non-send, a temporary Steering refusal followed by a switch, admission followed by worker loss, missing receipt, restart on each side of the dispatch fence and a stale receipt on a new binding. Only proven unsent items remain eligible. Race discard, unwatch, Stop All and Force End with completion and reservation. No suppressed item returns on reopen. Preserve the healthy pause/resume path, successive Steering entries, Pi idle receipts and user queue priority outside recovery.

### E. Projection and capacity

Use a reply reference and an attachment with several returns. Compare queued, admitted, reconnected and paged views with the actual provider payload. Check the original editable text, separate display groups, no silent notice and no private payload on LAN. Exceed the destination budget: no write, no lost item. Discard one result, shorten the message and verify only the remaining eligible items enter. Check upgrade from a pre-change database without reviving old deliveries.

### F. Observation repair is not parent replacement

Start a healthy callback with an outstanding receipt. Inject unknown notifications, a lost preview and a failed observer. No cleanup, new delivery or recovery bundle follows. Separately break the live link, finish another child during recovery and restore the same parent on attempt three. Deliver the original receipt and matching settlement in either order where supported. Check one native write for that claim, one entry, no extra model turn to recover it and normal scheduling of the later result without a fresh user message. Repeat while paused: reattachment cannot clear the pause.

Repeat with a possibly written claim and three failed attempts. Only the parent is targeted for cleanup; a replacement observer, stale receipt or reopening cannot make that claim portable. The next direct send includes only the other, proven unsent result. Contrast an explicit Stop All during backoff: cancel recovery and suppress affected late returns. Count native writes, not just visible rows.

## Current-document impact

On delivery synchronize [architecture](../../../../../architecture.md), the runtime and ledger sections above, [interaction and sessions](../../../../../specs/interaction-and-sessions.md#background-delegation) and [presentation](../../../../../specs/presentation.md). This file is a target, not an amendment to current behavior.
