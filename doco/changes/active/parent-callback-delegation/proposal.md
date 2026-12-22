<!-- doco:lifecycle v=1 created-at=2026-12-22T08:30:37Z completed-at=- archived-at=- -->
# parent-callback-delegation

## Purpose
A main agent currently needs another user message to delegate after some managed callbacks. This interrupts a normal implement, verify and correct workflow.

## Scope and acceptance
Allow a main agent to initiate and manage subtasks in an admitted user turn or an entered task or command callback, including successive follow-ups. Never grant managed children a delegation bridge. Preserve capacity, call identity, binding, controller and native permissions. Results remain untrusted data; callback delivery cannot create a standalone session. Verify positive follow-up and negative child, stale and pre-entry cases on the Pi and MCP paths.

## Result
Pending — not completed.
