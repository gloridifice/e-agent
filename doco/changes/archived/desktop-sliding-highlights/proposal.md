<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T09:55:55Z completed-at=2026-12-21T08:38:33Z archived-at=2026-12-21T08:38:37Z -->
# desktop-sliding-highlights

## Purpose
Settings navigation snaps between selections and fades each hovered row separately. Give it the independent sliding backgrounds already used by conversation tabs and tool activity without maintaining another animation implementation.

## Scope and acceptance
Extract a reusable desktop highlight component and document it in the desktop style guide. Hover follows the pointer between measured targets, fades on entry and exit, and continues under the opaque selection. Click and keyboard navigation move selection independently without moving labels or hit areas. Rapid changes redirect in flight and reduced motion snaps both layers. Keep existing tab scrolling, drag behavior and tool wrapping. Do not change page contents, settings persistence, modal size or project-tree motion. Verify desktop compilation and scoped GPUI interaction, including Settings navigation.

## Result
Settings navigation, conversation tabs and tool activity now use SlidingHighlights. The desktop style guide describes their independent hover and selection behavior. Desktop check, formatting, keyboard interaction and activity row tests passed. A temporary GPUI paint probe confirmed that a stationary pointer retained its own highlight while keyboard selection moved, crossing the selected item tracked both layers, pointer exit cleared only hover, and reduced motion snapped to the targets. Real-window review of tab dragging, scrolling and wrapped tool rows remains pending; the owner accepted this limitation for archival.

## Verification
Desktop checks, formatting, keyboard and activity tests, and the GPUI paint probe passed as described above.
