<!-- doco:lifecycle v=1 created-at=2026-12-19T10:24:21Z completed-at=2026-12-19T11:25:18Z archived-at=2026-12-21T07:27:34Z -->
# dictation-correction

## Purpose
Desktop currently needs a supported live agent to clean up dictation, and that agent receives no conversation context. Let the user correct technical terms using nearby dialogue without waiting for an agent, starting one or adding a turn. Give other features the same read-only selection capability without making them prepare an agent handoff.

## Scope and acceptance
- Factor typed, conversation-scoped history selection beneath handoff. Combine an explicit set of record kinds with all history, a sequence interval, the latest messages or the latest turns and an optional character budget. Preserve chronological order, existing exclusions, handoff formatting, coverage, compaction and budgeting.
- Replace agent-based dictation refinement, including its private protocol, with an opt-in Desktop correction interface. Ship one provider: direct DeepSeek official API, fast non-thinking inference. Preserve agent-generated titles and all recognition engines. A legacy refinement preference must not authorize a new recipient.
- Use the last three turns of finalized user and assistant text, including committed messages in the active turn, newest first for budgeting and chronological for delivery, up to 6,000 characters. Read original dialogue, not summaries, tools, reasoning or live deltas. Disclose the data sent, including read-only draft context and vocabulary. Keep credentials out of configuration, transcripts and logs.
- Show progress until correction finishes. Insert only the corrected utterance once at the captured selection, or the original recognition on failure or timeout. Never submit automatically, overwrite a changed draft or deliver after cancellation. Support correction without history or a running agent.
- Verify the real provider with synthetic data and exercise Desktop success, fallback and cancellation. No new recognition engines, terminal dictation, other correction providers, remote history export, or new agent tools.

## Result
Desktop correction now uses the direct DeepSeek adapter, with an independent opt-in and guarded insertion after recognition. Local context selection shares the handoff projection without opening a lease. Agent-generated titles remain; local session IPC version 47 removes the old refinement exchange. Windows fixture and regression checks passed. The live DeepSeek test recovered a project name from synthetic dialogue and preserved timing and negation within the five-second deadline.
