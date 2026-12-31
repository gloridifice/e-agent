<!-- doco:lifecycle v=1 created-at=2026-12-31T09:40:03Z completed-at=- archived-at=- -->
# desktop-bot-activity

## Purpose
Desktop alternates the Workspace Bot badge between a general status and an assignment count. That can hide decisions, confuse passive watches with foreground work and make users wait to see what is running. Show the most important current fact continuously, with the rest available on hover.

## Scope and acceptance
Derive local Bot presentation from the session lifecycle and current task evidence. Replace the sidebar rotation and emoji with one deterministic badge. In descending priority: coordinator decision (15), coordinator failure or connection error (14), blocked assignments (13), failed assignments (12), coordinator thinking or tool use (11), working assignments (10), active watches (9), other background jobs (8), otherwise blank. Count distinct targets per assignment or watch category and distinct jobs for background work. Use Lucide icons except for the existing assignment spinner. Hover reveals all nonempty categories. Keep avatar unread counts and remove the redundant Bot check, without changing read receipts.

Only current assignments participate. A live failure clears on recovery or assignment settlement; final failed or uncertain records remain in Status, not as sticky alerts. Count active watch intervals, not pending callbacks. Background jobs cover non-watch live child rows if supplied, not side questions; do not enable new Bot tools. Without a coordinator subscription show only available assignment and unread evidence. Treat a coordinator disconnect as a connection error, not a decision.

Changes take effect on evidence updates, not a timer. Keep foreground feedback through streaming and tool gaps. The chat tail uses the same Lucide thinking or tool glyph with three dots only for the coordinator's foreground work, even when a higher priority assignment alert wins the sidebar. Preserve target Status rows, avatar behavior, reduced motion and ordinary sessions. Do not change authority, scheduling, callback delivery, persistence or transport. Replace the conflicting Desktop Bot presentation rules only when delivered.

## Result
Pending — not completed.
