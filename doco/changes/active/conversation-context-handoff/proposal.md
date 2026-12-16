<!-- doco:lifecycle v=1 created-at=2026-12-16T03:13:47Z completed-at=- archived-at=- -->
# Conversation context handoff

## Purpose
Users should be able to continue one conversation across Pi, Codex and Antigravity without losing the work discussed earlier. The current bounded export is a display-oriented prefix, not a faithful representation of conversation context.

## Scope and acceptance
- On a fresh binding, deliver the latest verified conversation summary and every subsequent finalized user/assistant text and tool summary in order, with record references. Before compaction, start at the beginning. On verified native reuse, send only the uncovered delta. Never retransmit a previous handoff as user history.
- Register scoped history search and paged reads with each agent. Keep tool payloads private unless explicitly authorized for the current binding; use only the original immutable snapshot and never collect the retrieval response as another snapshot.
- Treat every verified successful manual, automatic, or capacity-triggered compaction as a candidate for the same durable checkpoint. Use <code>/compact</code> with native instructions where supported; do not require a separate checkpoint command. Reuse a native summary only when its complete, shareable input and exact application boundary are proven; otherwise use the qualified isolated inference path on complete application turns or report why the checkpoint could not advance. Retain all original history and the exact uncovered tail. Capacity automation requires evidence before admission, with unsent input preserved on failure.
- Leave offline history limits, DSH routing, admission, settlement, workspace, cancellation and no-replay fences intact. Verify live transports as well as storage and routing regressions.

## Result
Partial delivery. Fresh bindings receive durable checkpoints and all subsequent model history. Qualified Pi native reuse receives only the uncovered suffix. Separate controller approval gates paged access to saved tool fields. The active follow-up unifies native and application checkpointing; installed cross-agent acceptance and effective model-budget qualification are still required.
