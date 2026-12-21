<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T05:32:42Z completed-at=2026-12-21T08:27:33Z archived-at=2026-12-21T08:27:36Z -->
# desktop-theme

## Purpose
Desktop colors and radii are scattered across GPUI defaults, workspace controls and conversation renderers. Give users one small, desktop-only startup override without changing terminal themes.

## Scope and acceptance
Read optional desktop-theme.toml in the frontend configuration directory. Overlay partial [colors] (#RRGGBB) and [radius] (six integer sizes, 0–32 logical pixels) on embedded Ferra. Reject unknown keys and invalid values as a unit, report the error and start with Ferra. Apply resolved roles to GPUI, workspace, menus, conversation and Preview including diff markers. Keep dock handles usable at zero radius and preserve circles. Check parsing, fallback, compilation and fixture appearance. Document the startup contract. No runtime switching, theme discovery, typography, syntax palettes or full light-mode support.

## Result
Delivered the Desktop startup theme override for colors and radii, with whole-file fallback for invalid input. A later change added in-app presets; the startup overrides apply to the selected base.

Verification: The scoped `partial_overrides_preserve_each_base_and_invalid_files_fall_back_as_a_unit` test passed for partial, invalid and zero-radius values. In a hidden Windows mock at 1500 × 1000 and 125% scale, an isolated configuration applied a green accent and zero large radii. The Preview divider remained draggable and moved 60 pixels; the send control remained circular. The process stayed hidden. Desktop build and workspace formatting passed.
