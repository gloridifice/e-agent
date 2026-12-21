<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-21T08:56:29Z completed-at=2026-12-21T09:16:16Z archived-at=- -->
# desktop-quota-countdown

## Purpose
Quota cards show the local reset time but leave users to work out how long they have to wait.

## Scope and acceptance
- Keep the local reset time at the left. Right-align the localized countdown on the same line, using the same text size and color for every agent.
- Show at most two nonzero whole units (`d`, `h`, `m`, largest first), without rounding or showing seconds. Show `<1m` before expiry and a localized waiting-for-reset label at expiry. Omit the row when there is no reset timestamp.
- Update the visible card at countdown boundaries without changing provider probe cadence or continually refreshing the window.
- Verify layout and an elapsed countdown boundary in the native hidden Desktop, and check formatting and expiry with focused tests.

## Result
Delivered the shared desktop quota countdown without changing provider probe cadence.

Verification: the focused countdown test passed. Native Windows hidden runs at 1500 × 1000 verified all three cards in Chinese and English, including a narrowed sidebar and a pinned minute rollover. Synthetic reset values verified the sub-minute, expired and missing-time states. A temporary timer trace confirmed wake-up before the next capture and cancellation after dismissal or sidebar folding. No live account was used.
