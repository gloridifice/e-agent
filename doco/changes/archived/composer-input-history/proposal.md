<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T06:57:25Z completed-at=2026-12-21T08:17:38Z archived-at=2026-12-21T08:17:42Z -->
# composer-input-history

## Purpose
Prevent accidental draft replacement at wrapped row boundaries and make recent inputs recoverable in both conversation editors.

## Scope and acceptance
Keep bounded input history private to the conversation, without changing persistence or submission. Empty editors recall immediately. From a nonempty draft, move by visual row, then require two distinct same-direction presses at the boundary. Editing, clicking or moving cancels the guard. Browse in single steps and restore the original draft past the newest entry. Give composition and completion priority. Desktop records submissions and saves the complete unselected draft on composer Ctrl+C before clearing; preserve selection copy and other surfaces. Update interaction rules and TUI help. Verify navigation and recovery with scoped tests.

## Result
Desktop and terminal composers now navigate private input history with a visual-row boundary guard and restore the draft when leaving history. Desktop also retains a cleared draft and its attachments for recall.

Verification: `cargo test --locked -p e-tui --lib -- history --test-threads=1` passed 29 filtered tests, including boundary confirmation, repeated-key rejection, interrupted navigation and draft restoration. The Desktop `composer_history_preserves_tokens_and_pending_imports` GPUI test passed, covering selection copy, Ctrl+C clearing, recalled attachment references and pending imports. The current interaction contract and terminal help describe the controls. `cargo fmt --all --check` passed.
