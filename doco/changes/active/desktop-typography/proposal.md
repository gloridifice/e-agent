<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T08:24:20Z completed-at=- archived-at=- -->
# desktop-typography

## Purpose
Desktop tool rows compete with answers and fixed type sizes make mixed prose and code difficult to tune for different displays.

## Scope and acceptance
Use the TUI tool hierarchy for desktop tool and thinking rows. In Appearance provide searchable installed fonts, an optional glyph fallback per role before system fallback, and independent base sizes for prose and monospace, global zoom and multiplicative conversation (including composer) and Preview zoom. Render complete tool rows in monospace. Apply a further code-block zoom only to Markdown code blocks in their owning pane. Apply immediately, allow reset and restore from desktop state. Ctrl +/−/0 and Ctrl+wheel adjust global zoom. Fold completed runs of more than six tool/thinking rows after grouping, preserving three at each edge. Trigger on answers and explicit failure/interruption outcomes, not ordinary notices or a live tail. A count toggles the middle without changing Preview or history. Check the isolated demo for hierarchy, folding, resizing, controls and restart. Do not modify terminal behavior, OS fonts or shared service settings.

Default both roles to bundled JetBrains Mono Regular and Bold with system sans-serif fallback for Chinese. Preserve saved choices. Support read-only selection and copying in user bubbles and Preview without row hover fills. Keep user text out of Preview and retain the skill heading as a separate target.

Keep tool separators attached to the preceding call and pad both sides equally. Slide a lighter hover fill independently of tool selection. Stagger horizontal edges for both the hover fill and active conversation tab, but move tool fills together across rows. Fade tool text toward a softer highlight. Soften sidebar and tab hover fills, sliding only the tab hover independently of selection. Keep hover moving underneath selected tabs and tool calls, and slide the tool selection independently. Swap Preview directly when the latest result is ready, keeping the previous content visible until then. Respect reduced motion and stop scheduling frames at rest.

## Result
Implemented desktop typography, fallback selectors, layered zoom and expandable activity runs. Verified the Windows demo with independent Chinese fallbacks, restart, reset, a 47-row chain, Preview selection and code-only zoom. A temporary demo event probe verified Ctrl+wheel without consuming ordinary scroll. The 33 desktop tests, eight component tests, formatting and Clippy checks passed. Popup font sizing changes are local to the yummy-gpui checkout; its gitlink is unchanged.
