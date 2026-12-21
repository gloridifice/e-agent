<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T02:49:14Z completed-at=2026-12-21T08:04:32Z archived-at=2026-12-21T08:04:35Z -->
# desktop-session-navigation

## Purpose
Browse conversations from the desktop keyboard without opening every intermediate session.

## Scope and acceptance
Add repeatable desktop shortcuts. Alt+J/K step to the previous/next visible conversation across projects, revealing the sidebar. Alt+H/L step left/right among conversation tabs in the current strip. Skip headers and collapsed rows, stop at edges, and restart from the active conversation on axis changes. Highlight and reveal the candidate immediately. After 250 ms on the same candidate, use normal click activation. Escape or pointer selection cancels the pending switch. Preserve drafts, input ownership and terminal bindings. Verify navigation and cancellation in desktop tests and document the shortcuts.

## Result
Implemented repeatable, rebindable desktop navigation with cancellable delayed activation.

Verification: `cargo test -p e-desktop --bin e-desktop shortcuts` passed, including virtual-clock checks for delayed attachment, cross-project traversal, a folded sidebar, skipped collapsed rows, Escape, track changes and repeat. `cargo test -p e-tui -p e-frontend --lib key_mapping` passed. The GPUI navigation test also exercises a pointer press cancelling delayed activation; pointer cancellation and visual styling have not been manually inspected.
