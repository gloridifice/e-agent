<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-22T03:09:10Z completed-at=- archived-at=- -->
# desktop-history-popover-motion

## Purpose
The sidebar history popovers appear and disappear abruptly. Give the change of visibility the same short, unobtrusive motion as other desktop overlays.

## Scope and acceptance
Fade conversation and project history in and out in place. Opening focuses search immediately; closing drops focus and pointer handling immediately, including the outside-click layer. Reopening during exit reverses the fade, and reduced motion skips it. Search, scrolling, and the delete confirmation do not replay the entrance. Verify both history triggers, rapid reopening, keyboard dismissal, and pointer input through the closing visual in a hidden native fixture.

## Result
Both history popovers now fade in and out in place. The closing visual preserves the visible rows without retaining focus, click targets, or scroll handling. The motion follows the desktop reduced-motion preference.

Windows hidden native fixtures at 1500 × 1000 verified intermediate fade frames, reopening after outside dismissal, immediate clicks through the closing visual, search and Escape from delete confirmation, and immediate open and close with reduced motion. A 35-row fixture verified that fading out preserves the scrolled slice. The locked desktop build, scoped formatting, and diff checks passed.
