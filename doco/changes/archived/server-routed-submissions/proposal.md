<!-- doco:lifecycle v=1 created-at=2026-12-10T02:09:14Z completed-at=2026-12-10T03:10:47Z archived-at=2026-12-21T07:28:40Z -->
# Server-owned routed submissions

## Purpose
The composer currently mixes the user's next-message selection with the live native binding. Confirming an attached model selection immediately requests a binding change, which requires settled work. Shared input carries text separately from route selection, so a message cannot retain its own destination while awaiting delivery. Shared ASAP currently means qualified Codex native steering rather than a conversation-level submission policy.

Separate frontend selection from backend execution. Let the server own routed submissions and delivery scheduling, while native adapters remain responsible for execution, exact consumption evidence and authoritative settlement.

## Scope and acceptance
- Agent, model and effort selection describes subsequent submissions, preserves the draft and does not by itself mutate or start a native session. Selection is available in ordinary composer contexts regardless of draft contents or running work; existing modal input ownership remains intact.
- Each submission captures its text, exact target route and ASAP or AfterTurn policy together. Later frontend choices cannot retarget accepted work. The frontend's next-message selection and the server's active binding are distinct state.
- The conversation server owns bounded admission, ordering, cancellation, progress and delivery tracking. ASAP has priority over AfterTurn, with FIFO inside each class. Scheduling is agent-neutral; native steering, interrupt settlement and ordinary prompt admission remain capability-qualified adapter operations.
- Cross-agent ASAP requests a controlled handoff: interrupt the source where supported, await authoritative settlement, prepare and confirm the target, then send the captured message. Cross-agent AfterTurn leaves the source running and performs the handoff after settlement. Unsupported or uncertain native operations remain explicit rather than being reported as successful delivery or automatically replayed.
- Queued entries retain their own route through source changes, disconnect and control transfer within the live service. Server acceptance and native consumption are separate outcomes. Preserve current same-user control fencing and conservative restart behavior; this change does not promise crash-resumable queues.
- In the queue strip, insert `↱ <AgentName>` between the delivery marker and message preview only where the scheduled entry requires an agent transition. Examples: `⌁ ↱ pi message` and `○ ↱ codex message`. Determine transitions in actual dispatch order, starting from the active agent; recompute after cancellation and scheduling changes. Consecutive entries for the same destination need only the first transition label. Model- or effort-only differences do not produce this label.
- Keep each queue entry on one row and preserve the delivery marker and route hint before truncating the preview. The hint is presentation metadata, never prompt content. Existing transcript switch notices remain tied to actual commits.
- Verify route capture, selection during active work, ordered cross-agent ASAP/AfterTurn handoff, cancellation-driven hint updates, failure recovery, stale-event rejection and existing qualified native consumption behavior at their owning boundaries.
- Synchronize delivered changes into the current architecture and interaction, runtime, presentation and storage contracts where affected. Do not edit the root README.

Non-goals: simultaneous parent agents in one conversation; new native steering guarantees; weakening settlement or approval fences; rollback of tool effects; automatic replay after uncertain delivery; new DSH native capabilities; rich-input or macro expansion of the shared protocol; changes to shortcut defaults; unrelated change completion or archival.

## Result
Delivered private next-send route selection, server-owned ASAP and AfterTurn dispatch, qualified agent handoffs, and execution-order queue hints. Queue acceptance is separate from native admission; uncertain work is not replayed.

Windows process fixtures, focused frontend and IPC checks, both binary checks, formatting and Clippy passed. The separate architecture suite reports one pre-existing TUI module cycle, reproduced on the unchanged baseline. Live authenticated backends and physical terminal compatibility were not tested.
