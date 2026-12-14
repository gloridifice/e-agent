<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T08:24:20Z completed-at=- archived-at=- -->
# desktop-typography

## Purpose
Desktop tool rows compete with answers and fixed type sizes make mixed prose and code difficult to tune for different displays.

## Scope and acceptance
Use the TUI tool hierarchy for desktop tool and thinking rows. In Appearance provide searchable installed fonts, an optional glyph fallback per role before system fallback, and independent base sizes for prose and monospace, global zoom and multiplicative conversation (including composer) and Preview zoom. Render complete tool rows in monospace. Apply a further code-block zoom only to Markdown code blocks in their owning pane. Apply immediately, allow reset and restore from desktop state. Ctrl +/−/0 and Ctrl+wheel adjust global zoom. Fold completed runs of more than six tool/thinking rows after grouping, preserving three at each edge. Trigger on answers and explicit failure/interruption outcomes, not ordinary notices or a live tail. A count toggles the middle without changing Preview or history. Check the isolated demo for hierarchy, folding, resizing, controls and restart. Do not modify terminal behavior, OS fonts or shared service settings.

## Result
Implemented desktop typography, fallback selectors, layered zoom and expandable activity runs. Verified the Windows demo with independent Chinese fallbacks, restart, reset, a 47-row chain, Preview selection and code-only zoom. A temporary demo event probe verified Ctrl+wheel without consuming ordinary scroll. The 33 desktop tests, eight component tests, formatting and Clippy checks passed. Popup font sizing changes are local to the yummy-gpui checkout; its gitlink is unchanged.
