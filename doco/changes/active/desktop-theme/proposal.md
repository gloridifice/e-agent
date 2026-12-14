<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T05:32:42Z completed-at=- archived-at=- -->
# desktop-theme

## Purpose
Desktop colors and radii are scattered across GPUI defaults, workspace controls and conversation renderers. Give users one small, desktop-only startup override without changing terminal themes.

## Scope and acceptance
Read optional desktop-theme.toml in the frontend configuration directory. Overlay partial [colors] (#RRGGBB) and [radius] (six integer sizes, 0–32 logical pixels) on embedded Ferra. Reject unknown keys and invalid values as a unit, report the error and start with Ferra. Apply resolved roles to GPUI, workspace, menus, conversation and Preview including diff markers. Keep dock handles usable at zero radius and preserve circles. Check parsing, fallback, compilation and fixture appearance. Document the startup contract. No runtime switching, theme discovery, typography, syntax palettes or full light-mode support.

## Result
Pending — not completed.
