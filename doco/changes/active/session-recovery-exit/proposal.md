# Exit stalled shared conversations

## Purpose

A worker can stop before confirming delivery. The Desktop must not treat this as a permission review or leave the user unable to continue or close the tab.

## Scope and acceptance

- Distinguish actual decisions, a retired worker eligible for a fresh send, live work with unconfirmed settlement, and a cleanup hold. A controller's new ordinary send attempts continuation in the same conversation without a recovery review, even after unknown cleanup or reopening. Preserve actual work exclusion, decisions and authority. Surface real failures and allow another send. The old input is never sent again. Preserve private drafts, history, and the selected route. Ordinary recovery retains the unsent queue.
- Tab closing is possible by pointer and keyboard even during decisions or uncertainty. Closing does not answer a review, stop the agent, or delete the session. Explicit Stop discards unsent messages without claiming to retract an attempted send.
- A separate, confirmed Force End targets only the local controller's own conversation work through service-owned handles. Release the operational wait only after verified cleanup; do not assert a delivery or run outcome. If proof is missing, preserve the unknown outcome. Allow closing the tab or sending a new message without silently retrying anything.
- Cursor and Antigravity can receive a targeted interrupt before their first native echo. Native packet handling and adapter implementation are out of scope. Verify with scoped service and Desktop workflow regressions; include isolated pointer, keyboard and service checks without using live accounts.

## Result

The shared service and Desktop changes are implemented. Scoped offline tests passed for pre-echo interruption, stopping during model confirmation, verified and unverified force-end, and the Desktop's confirmation, draft and close behavior. Keep this change active for native integration acceptance; no live prompts or shipping build were run.
