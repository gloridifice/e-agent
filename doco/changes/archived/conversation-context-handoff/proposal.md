<!-- doco:lifecycle v=1 created-at=2026-12-16T03:13:47Z completed-at=2026-12-16T08:54:57Z archived-at=2026-12-21T07:25:07Z -->
# Conversation context handoff

## Purpose
Users should be able to continue one conversation across Pi, Codex and Antigravity without losing the work discussed earlier. The current bounded export is a display-oriented prefix, not a faithful representation of conversation context.

## Scope and acceptance
- On a fresh binding, deliver the latest verified conversation summary and every subsequent finalized user/assistant text and tool summary in order, with record references. Before compaction, start at the beginning. On verified native reuse, send only the uncovered delta. Never retransmit a previous handoff as user history.
- Register scoped history search and paged reads with each agent. Keep tool payloads private unless explicitly authorized for the current binding; use only the original immutable snapshot and never collect the retrieval response as another snapshot.
- Treat every verified successful manual, automatic, or capacity-triggered compaction as a candidate for the same durable checkpoint. Use <code>/compact</code> with native instructions where supported; do not require a separate checkpoint command. Reuse a native summary only when its complete, shareable input and exact application boundary are proven; otherwise fix the retained suffix at the last `context.fallback_turns` complete turns (default 10) at completion. Preserve the last verified summary, explicitly identify any gap and append all later turns. Do not generate a replacement summary. Without a completion event, keep full effective history unless the transport bound or a conservative estimate against the confirmed model's advertised window calls for a shorter suffix. Keep all original records locally and provide a bounded search/read index for overflow instead of generating text. Preserve unsent input on failure.
- Leave offline history limits, DSH routing, admission, settlement, workspace, cancellation and no-replay fences intact. Verify live transports as well as storage and routing regressions.

## Result
Delivered verified native summary reuse, fixed whole-turn fallback, local record indexes and separately approved reads of historical tool fields. Handoffs check transport and estimate prompt size when the live model advertises a window; the estimate cannot guarantee provider acceptance. Service tests exercised automatic Pi compaction, Codex fallback, restart and authorized retrieval. Installed Pi and Codex passed loopback tests. Antigravity passed controlled ACP and OAuth fixtures, accepted in place of a credentialed run.
