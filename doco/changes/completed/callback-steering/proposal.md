<!-- doco:lifecycle v=1 created-at=2026-12-25T03:21:41Z completed-at=2026-12-25T04:14:47Z archived-at=- -->
# callback-steering

## Purpose
An active parent cannot use completed background work until it finishes its run. Deliver ready results through native Steering when the owning run qualifies.

## Scope and acceptance
Pi can receive command and child results during work; Codex can receive child results during a qualified turn. Keep callbacks distinct from user prompts and deliver each result at most once. Respect pause, queued user input, authority and binding ownership. Idle parents still wake; unsupported parents retain settled delivery. No new frontend controls or task types.

## Result
The shared Steering policy now delivers eligible callbacks during active Pi and Codex runs. Confirmed non-delivery preserves idle fallback; uncertain delivery is never replayed. Scoped recovery tests, native protocol fixtures and independent review passed.
