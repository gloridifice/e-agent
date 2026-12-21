<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-08T02:43:52Z completed-at=2026-12-21T08:05:28Z archived-at=2026-12-21T08:05:32Z -->
# cache-detached-model-catalogs

## Purpose
A slow or failed startup probe can leave the model picker with no selectable models even when a previous run discovered them. Separately, the temporary response indicator can touch the composer border when the transcript fills the viewport.

## Scope and acceptance
- Keep the last successful detached model directory per backend in the private application state. Browse and select cached routes during refresh or after failure, without weakening native route confirmation before a send.
- Replace the saved directory after each successful probe, including an empty result. A failed probe preserves the last good directory and shows the failure; no native session or credential changes are part of discovery.
- Give each detached catalog probe 20 seconds. Verify persistence across application restarts, failure recovery, and replacement on success.
- Leave one blank row between the temporary response indicator and the composer when there is room, without adding a transcript row or interrupting consecutive tool activity.

## Result
Implemented the detached catalog cache and response-indicator spacing.

Verification: An isolated terminal run loaded a saved catalog after restart, observed an 11.5-second successful replacement, then preserved and selected the saved route after a 20.4-second timeout. The storage regression covers an empty replacement without affecting another backend. The full-viewport spacing regression fails before the layout fix and passes after it.
