<!-- doco:lifecycle v=1 created-at=2026-12-15T07:36:14Z completed-at=2026-12-15T08:06:51Z archived-at=2026-12-21T07:28:51Z -->
# Session callbacks and independent sessions

## Purpose
Long commands should not hold up an agent. Users also need to direct an agent to start an independent conversation instead of a reporting child.

## Scope and acceptance
Shared Pi and Codex agents can start, inspect and cancel asynchronous commands. Desktop and TUI show progress and outcomes. A bounded result wakes only the idle owning binding through the same durable callback queue as delegation. Preserve native permissions, support timeouts and independent capacity, and do not replay uncertain results. Only on explicit user request, an agent may start an independent ordinary session with an existing workspace, route, optional title and initial prompt. Return startup status, never its later outcome. No new slash commands, automatic worktrees or process restoration after restart.

## Result
Shared Pi and Codex now support background commands, durable idle callbacks and independent main sessions. Desktop and TUI expose command logs and cancellation. Service fixtures verified command execution, result delivery, session admission and delegation compatibility. Pi companion and capacity tests, formatting and workspace Clippy passed. No live provider or manual UI test was run.
