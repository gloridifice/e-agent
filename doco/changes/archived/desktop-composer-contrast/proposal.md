<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-19T08:13:37Z completed-at=2026-12-19T08:26:15Z archived-at=2026-12-21T07:25:52Z -->
# desktop-composer-contrast

## Purpose
Hiding the toolbar makes an idle composer look empty and conceals which model and permissions the next message will use.

## Scope and acceptance
Keep available desktop toolbar labels and buttons visible and usable at lower contrast. Restore their existing contrast on activation without movement. Preserve activation triggers, layout, draft readability, reduced motion, dictation status, and all Send and Stop behavior. Do not add actions to remote sessions. Verify by hovering, opening a picker, typing and letting the draft go idle in the native fixture. Update the presentation contract.

## Result
Available secondary controls now stay in place at 65% opacity when idle and brighten on activation. Send, Stop, recording indicators and draft text retain their existing appearance and behavior.

Verification: the locked desktop build and formatting passed. Both scoped activation and picker focus tests passed on rebuild; the focus test initially failed and then passed three additional runs without changing its logic. A 2400 × 1600 hidden fixture confirmed hover and typing transitions, idle timeout, picker switching and continued editing. Draft pixels were unchanged and Send still transitioned from #6F5D63 to #FFBC96.
