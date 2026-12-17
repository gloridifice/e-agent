<!-- doco:lifecycle v=1 created-at=2026-12-16T02:14:52Z completed-at=- archived-at=- -->
# desktop-sidebar-lifecycle

## Purpose
Tab closure currently retires the row identity and loses live work, drafts and view state. Separate visibility, tab membership and work.

## Scope and acceptance
Tab-only closure preserves position, drafts, attachments, preview, viewport and live progress. Whether open or closed, idle rows offer one-step hide (minus) or permanent temporary deletion (red-hover trash), closing the tab if needed. The close shortcut does the same for idle conversations but only closes the tab during work. Tab ×, middle click and menu close remain tab-only. Busy rows offer yellow-hover stop, interrupting parent, children and pending prompts without resume. Require settlement before destructive actions and surface failures. Preserve search, /new, panel safeguards and ordinary composer cancellation.

## Result
Pending — not completed.
