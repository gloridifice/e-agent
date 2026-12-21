<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:25Z completed-at=2026-12-13T11:23:52Z archived-at=2026-12-21T07:28:13Z -->
# Settle local Pi input and reject unknown commands

## Purpose
An extension can handle ordinary text without a model run, leaving the actor waiting for an echo that will never arrive. Pi also treats unknown slash input as model text. Both cases bypass the intended input contract.

## Scope and acceptance
- Correlate a handled no-run admission and its confirmed settlement. Release the queue exactly once without a fake user echo or model run. Missing or foreign evidence must not unblock an uncertain send.
- Reject undiscovered Pi commands and skills before native prompt dispatch, including Record and macro paths. Give an actionable error, preserve supported commands, skills and reserved controls, and keep subsequent sends usable.
- Exercise both regressions across the shared session boundary. Do not change native retry or steering semantics.

## Result
Shared Pi now releases locally handled ordinary input after matching no-run admission and confirmed settlement, without inventing a user message or model run. Direct commands, skills and expanded Records must match the binding's catalog at queue acceptance and execution. Unknown or removed names no longer reach Pi as model text. Shared-session, adapter, transcript and frontend regressions passed, including steering and reload.
