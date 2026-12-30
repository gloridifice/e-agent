<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-30T02:41:15Z completed-at=- archived-at=- -->
# agy-daemon-settlement

## Purpose
Antigravity can return end_turn after intentionally launching a daemon. Requiring that process to exit before the user can continue needlessly retires the native session.

## Scope and acceptance
Allow a normal foreground turn to settle with explicitly identified running native run_command daemons. Keep bounded binding-local tracking and consume their late updates without admitting or affecting another prompt. Do not infer a process exit, relax permissions, change worker cleanup, or allow ordinary unresolved tools to settle. Verify same-session follow-up, late completion and negative controls with shared ACP tests and check the installed CLI in isolation. Update the current settlement and interaction contracts.

## Result
Pending — not completed.
