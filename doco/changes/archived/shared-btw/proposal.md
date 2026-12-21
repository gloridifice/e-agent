<!-- doco:lifecycle v=1 created-at=2026-12-19T13:27:36Z completed-at=2026-12-19T14:37:03Z archived-at=2026-12-21T07:29:10Z -->
# shared-btw

## Purpose
Implement [#27](https://github.com/gloridifice/e-agent/issues/27). The Pi-only companion cannot answer workspace questions in the shared clients. Users need a one-turn aside that stays visible without directing the main agent or becoming context.

## Scope and acceptance
Desktop and TUI use one shared service action for <code>/btw &lt;question&gt;</code> on an attached read-only-capable agent, including while busy. Reject invalid input, attachments, absent support and a fourth concurrent request without losing the draft or sending a prompt. Snapshot completed conversation context at admission. Run one ephemeral read-only worker on the live route and directory, with no elevation, delegation, callbacks, native history or queue interaction. Show only the final answer or failure at the original question. Desktop uses paired mirrored theme bubbles, a waiting indicator, selectable Markdown and no label, focus change or forced scroll. Reopening restores order, with abandoned requests interrupted. Neither half is accessible to subsequent models, history tools, handoff or compaction. No new shortcut, agent configuration, side pane or backend permission policy.

## Result
Desktop and TUI now share <code>/btw</code> for Pi, Codex and Claude Code. Up to three read-only questions run independently of the main turn. Answers, failures and interruptions stay in local display history and out of model context, retrieval and exports. This requires matching IPC v49 clients and service and upgrades storage to schema v23.

Windows checks covered concurrent completion, draft retention, read-only enforcement, history isolation, compaction and restart recovery. S accepted the fix for a lost Pi error after verifying the diagnostic both live and after restart. Desktop visual checks used hidden fixtures; native CLI checks used local model responses, not hosted providers.
