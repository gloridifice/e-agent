<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-29T08:10:20Z completed-at=- archived-at=- -->
# successive-callback-steering

## Purpose
After one callback enters a long-running parent through Steering, later results wait for the parent to stop. The service treats pending settlement as an outstanding dispatch even after native consumption.

## Scope and acceptance
Keep one native steer in flight, but allow successive callback batches in an eligible Pi or Codex parent. Keep each batch visible at its own confirmed entry. Settle the entered task IDs together on the owning parent outcome; a later refusal or unresolved steer must affect only that attempt. Only the latest entered callback supplies callback scope. Preserve user queue priority, route and assignment fences, idle delivery, and no replay on uncertainty. No storage or wire changes. Clarify the shared runtime contract. Verify repeated entry before parent settlement, user steering, final ledger states, and failure isolation with focused service tests.

## Result
Pending — not completed.
