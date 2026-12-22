<!-- doco:lifecycle v=1 created-at=2026-12-22T06:48:19Z completed-at=- archived-at=- -->
# Runtime: behavior kernel

## Purpose
Each worker and the host separately interpret deadlines and operation outcomes, making cancellation and recovery inconsistent.

## Scope and acceptance
Introduce e-agent-kernel for deterministic shared timing, progress, settlement and recovery. Wire it into production turns across all six routes, not a parallel test model. Check deterministic timer and transition boundaries, cancellation, stale events, detached recovery, six-route parity and delayed ACP startup. No hosted inference, native policy expansion or user data reset.

## Result
Pending — not completed.
