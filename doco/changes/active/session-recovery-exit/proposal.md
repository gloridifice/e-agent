# Exit stalled shared conversations

## Purpose

A worker can stop before confirming delivery. The Desktop must not treat this as a permission review or leave the user unable to continue or close the tab.

## Scope and acceptance

- Distinguish actual decisions, a retired worker eligible for a fresh send, live work with unconfirmed settlement, and a cleanup hold. A new ordinary message can recover the same conversation where the service verifies cleanup and its existing recovery guards allow it. The old input is never sent again. Preserve private drafts, history, and the selected route. Ordinary recovery retains the unsent queue.
- Tab closing is possible by pointer and keyboard even during decisions or uncertainty. Closing does not answer a review, stop the agent, or delete the session. Explicit Stop discards unsent messages without claiming to retract an attempted send.
- A separate, confirmed Force End targets only the local controller's own conversation work through service-owned handles. Release the operational wait only after verified cleanup; do not assert a delivery or run outcome. If proof is missing, leave the hold and allow the user to close the tab.
- Cursor and Antigravity can receive a targeted interrupt before their first native echo. Native packet handling and adapter implementation are out of scope. Verify with scoped service and Desktop workflow regressions; no real CLI inference or delivery build.

## Result

The shared service and Desktop changes are implemented. Scoped offline tests passed for pre-echo interruption, stopping during model confirmation, verified and unverified force-end, and the Desktop's confirmation, draft and close behavior. Keep this change active for native integration acceptance; no live prompts or shipping build were run.
