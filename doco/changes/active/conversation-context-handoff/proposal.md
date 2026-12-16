<!-- doco:lifecycle v=1 created-at=2026-12-16T03:13:47Z completed-at=- archived-at=- -->
# Conversation context handoff

## Purpose
Users should be able to continue one conversation across Pi, Codex and Antigravity without losing the work discussed earlier. The current bounded export is a display-oriented prefix, not a faithful representation of conversation context.

## Scope and acceptance
- On a fresh binding, deliver the latest verified conversation summary and every subsequent finalized user/assistant text and tool summary in order, with record references. Before compaction, start at the beginning. On verified native reuse, send only the uncovered delta. Never retransmit a previous handoff as user history.
- Register scoped history search and paged reads with each agent. Keep tool payloads private unless explicitly authorized for the current binding; use only the original immutable snapshot and never collect the retrieval response as another snapshot.
- Persist a verified conversation compaction checkpoint. Compact explicitly or only when the confirmed target budget requires it; carry forward a complete recent tail and retain the underlying history. Use only approved native models, reject unqualified coverage, and preserve unsent input and the source on failure.
- Leave offline history limits, DSH routing, admission, settlement, workspace, cancellation and no-replay fences intact. Verify live transports as well as storage and routing regressions.

## Result
Partial delivery. Fresh bindings receive durable checkpoints and the full subsequent model history. Settled Pi can generate an explicit checkpoint or compact to fit a verified destination transport bound. Qualified Pi native reuse receives only the uncovered suffix; unverified shared continuations are fresh. Separate controller approval gates paged access to saved tool fields. The change remains active for effective model-budget automation and installed Antigravity acceptance.
