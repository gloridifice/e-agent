<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-18T06:35:49Z completed-at=2026-12-21T08:38:37Z archived-at=2026-12-21T08:38:40Z -->
# desktop-transcript-scrollbar

## Purpose
Readers cannot see their position in a long desktop conversation or drag directly through its history.

## Scope and acceptance
Add a theme-aware rounded overlay thumb to the native transcript only. Show it at 3 px on wheel, touchpad, keyboard and explicit return navigation, and at 8 px on right-edge hover or drag. Use proportional size and position, no track or layout shift. Hide after one idle second with a 200 ms fade, respecting reduced motion. Do not show for automatic following or fitting content. Dragging must preserve history loading and resume following at the bottom. Leave Preview, composer internals and other lists unchanged. Update the presentation contract and check the native mock.

## Result
Implemented the overlay with the theme’s activity-detail color (Bark at 65% opacity in Ferra). The 1500 × 1000 hidden mock showed the thumb on wheel input, edge hover, drag, paging and explicit return, then hid it at rest. The desktop build, formatting check and focused paging and history-anchor tests passed. Physical touchpad input, reduced motion and live streaming were not tested separately; the owner accepted this limitation for archival.

## Verification
Hidden mock interactions, desktop build, formatting and focused paging and history-anchor tests passed as described above.
