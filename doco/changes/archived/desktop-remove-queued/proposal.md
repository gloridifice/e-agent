<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-18T09:32:03Z completed-at=2026-12-18T09:43:52Z archived-at=2026-12-21T07:26:42Z -->
# desktop-remove-queued

## Purpose
The keyboard cancellation policy cannot discard an arbitrary waiting message. Desktop users need to remove one prompt without touching other work or the current draft.

## Scope and acceptance
Show a red-on-hover close button beside Edit for editable ASAP and AfterTurn rows. A controller-fenced IPC action compares ID and expected text and removes only a still-waiting entry. Verify silent removal, unchanged draft and survivors, and rejection of stale removal. Preserve keyboard priority and native steering. Verify the background-only hourglass uses Mist in the sidebar and tabs. Check hidden desktop interactions and shared queue dispatch.

## Result
Desktop now discards selected waiting prompts through a controller-fenced removal request.

## Verification
The 1500×1000 hidden fixture showed both Mist hourglasses and red hover feedback. Clicking one AfterTurn and one ASAP close button preserved the remaining order, draft and child work without a notice. The Codex native fixture rejected a stale removal and verified the surviving dispatch order. All 33 desktop live tests passed.
