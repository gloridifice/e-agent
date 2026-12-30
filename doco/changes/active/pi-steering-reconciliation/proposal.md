<!-- doco:lifecycle v=1 created-at=2026-12-30T03:45:56Z completed-at=- archived-at=- -->
# pi-steering-reconciliation

## Purpose
A long Pi turn can outlive the steering receipt budget. A missing receipt currently retires the parent, although resending the text could duplicate it.

## Scope and acceptance
Give active shared Pi Steering four 120-second windows. Send user input or a result batch once; reconcile by identity up to three times and stop on confirmation. On exhaustion isolate unfinalized content, report the unconfirmed skip and free the slot without stopping the run. Keep uncertain input distinct from rejection and preserve queryable unreconciled results without replay. Verify later input and callback progress, late replies, withdrawal, stop and binding isolation. Do not change ordinary prompts, idle delivery, unrelated controls, other protocols or transport failure policy.

## Result
Pending — not completed.
