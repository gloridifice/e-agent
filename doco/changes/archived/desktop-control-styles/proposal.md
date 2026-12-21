<!-- doco:lifecycle v=1 created-at=2026-12-16T09:01:02Z completed-at=2026-12-16T10:36:57Z archived-at=2026-12-21T07:25:59Z -->
# desktop-control-styles

## Purpose
Settings actions often look like labels. Local background overrides hide hover feedback, and controls on the same row have unrelated heights, fills and outlines. Make actions recognizable at rest without adding visual weight to workspace navigation.

## Scope and acceptance
- P0: establish shared control sizes, theme-aware fills and a low-contrast 2 px inset stroke. Give ordinary property actions a visible surface, primary actions a solid accent, destructive actions a tint and final destructive confirmations a solid danger fill. Keep ghost actions transparent at rest. States must not move content or make disabled actions clickable. Show these roles in the native gallery and exercise them in mock Settings. Pause with both windows open for review.
- P1, after review: align native fields, selectors, steppers, choices and property rows, clarify limits, switches and secondary text. Keep native input behavior, keyboard ownership and selection distinct from hover.
- P2: expand gallery state comparisons and verify real Settings in all bundled themes, both languages, compact layouts and supported zoom extremes.

The desktop style guide owns the visual conventions. No change to storage, theme file schema, commands, focus policy, web replica, terminal client or vendor code.

## Result
Shared controls now use consistent geometry, semantic action fills and faint 2 px insets. Separate choices fade in place, while contiguous segments slide. Property rows reflow at narrow widths, step limits and disabled switches are inert, and the native gallery includes interactive state comparisons. Mock and gallery checks covered the bundled themes, both languages, reduced motion and 75–200% zoom. The desktop builds and 20 focused interaction and transcript tests passed.
