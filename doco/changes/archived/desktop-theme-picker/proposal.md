<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T07:36:19Z completed-at=2026-12-21T08:05:43Z archived-at=2026-12-21T08:05:47Z -->
# desktop-theme-picker

## Purpose
Offer a neutral dark and light desktop without requiring users to author a theme file. This extends the startup overrides from doco:desktop-theme with an in-app choice.

## Scope and acceptance
Settings > Appearance switches between Ferra (default), Dark and Light immediately. Use neutral surfaces and blue accents for the new presets. Persist the choice with desktop state, separate for live and demo, and preserve startup file overrides on the selected base. Check the workspace, charts, code, diagrams and math after switching and restoring the choice. Keep terminal settings, custom theme discovery and OS-following modes out of scope.

## Result
Implemented immediate theme selection with preview cards and desktop-state persistence.

Verification: The isolated Windows demo switched between all three presets and restored Dark on restart. Checked the table and chart, highlighted Rust, math and Mermaid in the demo. The locked desktop/server build, desktop formatting check and 10 scoped theme/content tests passed. Live sessions were not opened.
