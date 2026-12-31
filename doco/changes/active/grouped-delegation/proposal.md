<!-- doco:lifecycle v=1 created-at=2026-12-31T02:18:15Z completed-at=- archived-at=- -->
# grouped-delegation

## Purpose
Parallel delegation wakes the parent for each finished child, even when the parent needs every result before acting. [Issue #42](https://github.com/gloridifice/e-agent/issues/42) requests an opt-in join.

## Scope and acceptance
Add `e_delegate_batch` to ordinary shared Pi and MCP parents. One call admits a closed list of 2–8 children or none, then reports all outcomes in submission order in one callback. Failures and cancellations do not end the wait early. Unconfirmed work remains inspectable without guessing an outcome or waking the parent with a partial group. Default `e_delegate`, manual delegation, Bot assignments, and provider-native tools are unchanged.

Verify duplicate calls, capacity and partial startup failure, immediate independent returns, suppression, and recovery without worker or attempt replay. Use isolated fixture data.

## Result
Pending — not completed.
