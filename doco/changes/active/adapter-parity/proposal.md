<!-- doco:lifecycle v=1 created-at=2026-12-20T13:41:19Z completed-at=- archived-at=- -->
# Shared controls and application tools for all six agents

## Purpose
Switching agents should not strand side questions, context management or access to the conversation's tools. The service currently couples side questions to a sandbox feature, the two frontends disagree about compaction, and having native tool events does not mean the agent can invoke an e tool.

## Scope and acceptance
- A local Desktop or TUI controller can ask <code>/btw</code> on Pi, Codex, Claude Code, Cursor Agent, Antigravity and DSH. Keep the separate worker and display-only exchange, but instruct it to inspect without changing anything instead of selecting an execution restriction. This is model guidance, not a security guarantee. Do not change native permissions or the meaning of explicitly restricted delegation.
- A settled local binding of every agent accepts bare <code>/compact</code> when an eligible prefix exists. Use qualified native controls where possible. Otherwise shorten the next effective context with a durable application handoff to a fresh worker. Preserve the original transcript, verified summaries and a complete recent turn. Report which kind ran; no hidden model call, replay, false coverage or silently ignored options.
- Every shared agent must have a genuine application-tool path. Verify invocation and results, not just inventory. Cover history retrieval, capabilities, managed delegation and task operations, standalone session launch, model aliases and background command support individually. Close feasible gaps without bypassing native policy. A missing required path remains a gap, not a pass inferred from another agent or from a native tool of the same name.
- Keep shared behavior consistent across the service, prompts, localized help and client commands. No expansion of visitor authority, automatic trust, changes to saved credentials, global MCP setup or permission bypass. Preserve queues, ordinary permission reviews, tool result attribution, storage compatibility and delivery uncertainty.
- Record per-agent evidence for successful and rejected operations and obtain independent review of the committed implementation. Separate protocol fixtures, native offline runs and any explicitly scoped hosted validation. Keep unavailable checks and remaining capability differences visible.

## Result
Pending — not completed.
