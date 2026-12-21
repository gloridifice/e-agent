<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T06:23:20Z completed-at=2026-12-21T08:04:13Z archived-at=2026-12-21T08:04:16Z -->
# desktop-charts

## Purpose
Let desktop users read inline charts without executing model code or loading external data.

## Scope and acceptance
Offer desktop-scoped model guidance. Render closed echart Markdown blocks as themed native bar, line, area or pie charts with copyable original JSON. Keep unsupported, incomplete and oversized input readable as code. Check parsing, desktop builds, themes and shared-session boundaries. Exclude PNG, transformations and multi-series charts.

## Result
Implemented native charts with validated, bounded Markdown-node data and existing block copy. Desktop attachment advertises support for parent launch instructions on Codex, Pi, Antigravity and DSH ACP. WebSocket DSH lacks a separate guidance channel and remains unchanged.

Verification: Release desktop and server built. All 22 selected content, theme and live tests passed. Workspace formatting, all-targets check and Clippy passed with warnings. Windows fixtures showed four chart kinds, a custom accent and panel, and scrolling a mixed 2,000-message conversation. Actual provider delivery, clipboard round-trip and mixed-chart paint percentiles remain unverified.
