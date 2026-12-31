<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-31T03:31:43Z completed-at=2026-12-31T04:47:59Z archived-at=- -->
# desktop-edit-overview

## Purpose
Let Desktop users review the files changed by live edit tools without rescanning a workspace or rereading individual calls.

## Scope and acceptance
Add an off-by-default Activity display switch. When off, do no overview collection or diff processing. When enabled, show a collapsible, explicitly Edit-only card below a settled live reply for successful file mutations, grouping repeated paths. Open supplied fragments in order in the existing Preview, falling back to tool Preview when no fragment is supplied. Exclude protected paths, failures, shell operations and history. Turning off clears cards. Persist only the preference. Reuse existing immutable tool snapshots on disk; cards and selections retain references and line counts, never snapshot bodies. Count supplied additions and removals per file in the background. Load Preview on demand and release preview content with the visible Preview. Show up to five file rows with internal scrolling for longer lists, without an expand-more control. Keep animated folding for the whole card, respecting reduced motion. No server changes, workspace reads, VCS, undo or model context changes. Document Desktop presentation and preference behavior. Include a native mock conversation that exercises the live card and per-file Preview with repeated edits, without connecting to a server.

## Result
Delivered the opt-in Desktop edit overview with temporary cards, line counts, internal scrolling and on-demand diff Preview. Reused the existing tool snapshots without changing the server or transcript format.

Verification: Five scoped Desktop tests passed on the current master baseline. Native mock acceptance confirmed scrolling past the first five files, opening a scrolled file in Preview and the final card styling. The maintainer accepted the demo.
