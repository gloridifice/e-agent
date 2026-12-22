<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-22T05:53:35Z completed-at=- archived-at=- -->
# dsh-startup-budget

## Purpose
Slow DSH cold starts can hit the native handshake deadline or the outer readiness budget before accepting an input.

## Scope and acceptance
Extend DSH initialize and session creation to 60 seconds each within a 90-second worker readiness budget for parent, handoff, side and delegated launches. Verify a cold start beyond the previous outer deadline with a local ACP peer. Keep model changes, cancellation and other adapters unchanged.

## Result
Pending — not completed.
