<!-- doco:lifecycle v=1 created-at=2026-12-31T02:19:53Z completed-at=- archived-at=- -->
# Shared project memory

## Purpose

Implement [#40](https://github.com/gloridifice/e-agent/issues/40). An explicit project convention saved in one conversation should still be available in another agent or Git worktree, even without a Workspace Bot.

## Scope and acceptance

- Share a single project collection with the existing Bot, ordinary local Desktop and TUI main sessions, and qualified independent/assigned main sessions. Keep separate projects isolated. Exclude scratch, temporary, side, child and visitor use.
- Add one live global setting (new installations on, unconfigured existing installations off); preserve explicit settings and keep Bot and manual management independent. Verify both defaults, onboarding Confirm, Back, Skip, Cancel and reopen, and Desktop editing from both entry points.
- Register `e_memory` in the eligible Pi and managed MCP inventories and remove the memory operations from `e_bot`. Inject up to eight current facts with explicit user-intent guidance. Verify read/write across Codex/Pi and worktrees, live setting changes and authority restrictions, ordering, literal recall and limits.
- Preserve IDs, sequence, text, pins and project ownership in the automated SQLite upgrade, including hidden Bots. Back up only the old facts and relevant ownership mappings. Verify retry, rollback, repeat open and unchanged refusal of newer schemas.
- No history reconstruction, synchronization copies, vector search, model-driven automatic extraction, or per-project switch. Document the upgrade, tool change and privacy limits.

## Result
Pending — not completed.
