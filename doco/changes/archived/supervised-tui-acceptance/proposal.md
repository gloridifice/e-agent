<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=2026-12-13T11:31:21Z archived-at=2026-12-21T07:29:52Z -->
# Drive real terminals and expose observable acceptance runs

## Purpose
IPC fixtures cannot tell whether a user can finish a workflow in the actual terminal. A repeatable acceptance command should let a human or AI inspect a selected scenario as it runs.

## Scope and acceptance
- Launch built e and its actual sibling service in a real PTY. Exercise user-visible operations and validate rendered results, not just process exit. Cover multiple Agent routes, including real Pi and Codex CLIs against isolated loopback providers. Label fixtures, native runs, skipped and failed checks distinctly.
- Provide stable scenario selection, bounded waits, failure exit status and per-run structured step and screen evidence. A read-only observer can follow one module during execution or review it later without taking terminal control.
- Isolate workspace, home, state and ports. No user credentials, paid requests, global settings changes or orphan services. Document prerequisites, cleanup, repeated execution, supervision and remaining physical/live gates.
- Run the merged audit fixes through a repeatable combined gate including adapter-specific checks, architecture and Bridge. Missing required dependencies cannot silently pass. Do not claim real hosted inference from offline runs.

## Result
The acceptance runner supports a full gate, selected modules and read-only live or recorded inspection. Seven real terminal scenarios exercise the frontend and service with native Pi and Codex over loopback and with controlled Antigravity and DSH ACP peers. Scoped integration checks cover the remaining boundaries. The testing guide describes local use and the manual Windows CI workflow.

Verification: Two consecutive Windows runs at clean revision 22ce41f passed the build and all 15 modules. Separate observer, failure, interruption and cleanup checks passed. Hosted models, installed Antigravity, deployed DSH and physical terminal compatibility remain outside the offline gate.
