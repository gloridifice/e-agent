<!-- doco:lifecycle v=1 created-at=2026-12-26T14:32:54Z completed-at=- archived-at=- -->
# One-shot session watches

## Purpose
Progress samples cannot tell an agent when another conversation's current work finishes. Polling wastes turns and can confuse successive runs. Add a passive one-shot return to the existing exact-ID observation surface.

## Scope and acceptance
Eligible local Pi and managed MCP parents and project-scoped Workspace Bots can register a bounded purpose, list their own watches and cancel without touching the target. Reject self, private or ineligible targets and duplicate Bot assignment waits. A live idle target returns immediately, absent or indeterminate targets do not subscribe, and concurrent observers can each watch several batches without duplicate wake-ups. Wait through real queued, native, decision, child, command and callback work, not passive subscriptions. Return success, failure, confirmed human interruption or uncertainty once, with bounded untrusted metadata and a history watermark, not target content or authority. Respect binding, permissions, pause/resume, Stop All and uncertain delivery; never restore subscriptions on restart. Keep invalidations inspectable and capacities independent.

Use the ordinary Desktop and TUI task and callback surfaces with distinct watch identity, target title, elapsed time and cancellation; Desktop title navigation must not take control. Bots show only ordinary conversation and working motion. No polling, persistent monitoring, registration UI, target controls or new access. Synchronize architecture and current contracts and verify in isolation. Remain active for review.

## Result
Pending — not completed.
