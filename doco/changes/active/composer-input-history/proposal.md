<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T06:57:25Z completed-at=- archived-at=- -->
# composer-input-history

## Purpose
Prevent accidental draft replacement at wrapped row boundaries and make recent inputs recoverable in both conversation editors.

## Scope and acceptance
Keep bounded input history private to the conversation, without changing persistence or submission. Empty editors recall immediately. From a nonempty draft, move by visual row, then require two distinct same-direction presses at the boundary. Editing, clicking or moving cancels the guard. Browse in single steps and restore the original draft past the newest entry. Give composition and completion priority. Desktop records submissions and saves the complete unselected draft on composer Ctrl+C before clearing; preserve selection copy and other surfaces. Update interaction rules and TUI help. Verify navigation and recovery with scoped tests.

## Result
Pending — not completed.
