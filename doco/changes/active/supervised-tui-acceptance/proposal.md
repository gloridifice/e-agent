<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=- archived-at=- -->
# Drive real terminals and expose observable acceptance runs

## Purpose
IPC fixtures cannot tell whether a user can finish a workflow in the actual terminal. A repeatable acceptance command should let a human or AI inspect a selected scenario as it runs.

## Scope and acceptance
- Launch built e and its actual sibling service in a real PTY. Exercise user-visible operations and validate rendered results, not just process exit. Cover multiple Agent routes, including real Pi and Codex CLIs against isolated loopback providers. Label fixtures, native runs, skipped and failed checks distinctly.
- Provide stable scenario selection, bounded waits, failure exit status and per-run structured step and screen evidence. A read-only observer can follow one module during execution or review it later without taking terminal control.
- Isolate workspace, home, state and ports. No user credentials, paid requests, global settings changes or orphan services. Document prerequisites, cleanup, repeated execution, supervision and remaining physical/live gates.
- Run the merged audit fixes through a repeatable combined gate including adapter-specific checks, architecture and Bridge. Missing required dependencies cannot silently pass. Do not claim real hosted inference from offline runs.

## Result
Pending — not completed.
