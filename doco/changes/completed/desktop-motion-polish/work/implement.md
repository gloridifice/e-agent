# Desktop motion

## 1. Baseline and goals
Desktop menus have immediate row fills; other controls use a mixture of immediate feedback and keyed transitions. Retain the unrelated font, crash, packaging and selection-scope changes in the worktree.

## 2. Overall approach
Use the existing measured highlight algorithm for the model picker and share it with `OptionsPopup` inside `yummy-gpui`. The desktop keeps model navigation, attachment actions and modal ownership.

## 3. APIs and data model
Track motion by window-local element identity. Retain only presentation data for exit visuals; do not retain actions or persist animation state. Remove the Preview source preference and accept legacy files with the old field.

## 4. Algorithms and rules
Keep pointer and keyboard tracks independent and clip to the scroller. Reset highlights when list identity changes. Exit visuals have no input. Reduced motion resolves immediately; settled frames do not schedule work.

## 5. Fixed decisions and discretion
Do not animate history, pointer-driven dragging, manual scrolling, old streamed text or snapshot replacement. Remove the Preview source footer; keep original copy. Do not change TUI or service behavior.

## 6. Verification and documentation impact
Check formatting, lint, scoped desktop interactions and a mock launch. Document guidance, Preview copy and legacy state behavior in current Doco. The dependency checkout remains uncommitted under the requested no-commit policy.
