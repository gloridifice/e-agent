<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-17T04:56:26Z completed-at=2026-12-17T05:09:25Z archived-at=2026-12-21T07:25:44Z -->
# Desktop completion edge cases

## Purpose
Review found cases where a fixed caret hid an IME transition from completion, a multiline suffix could prevent Pi extension dispatch, and a path search could spend unbounded work on entries that never become candidates.

## Scope and acceptance
Hide completion during preedit even when the selection is unchanged. Preserve quoted paths containing an internal at sign and suffix text, inserting the literal extension separator required by Pi. Prefer folders when browsing one directory. Count ignored entries and directories toward a traversal budget, check cancellation while visiting them and disclose partial results. Preserve the documented distinction between automatic search and an explicitly typed directory, the project boundary and the submission protocol. Verify with focused GPUI and filesystem regressions and a large project fixture.

## Result
Completion now reacts to IME preedit transitions even with an unchanged selection. Completing a Pi extension before a newline inserts the required space and preserves the original suffix. Single-directory browsing lists folders first. The scanner checks cancellation and a visit limit before applying ignore rules. Exhausting the visit or storage budget marks results as partial.

Verification: `cargo test --locked -p e-desktop` passed 125 tests, including fixed-selection preedit, multiline extension dispatch, nested ignore exceptions and interrupted scans. All three tests passed with `cargo test --locked -p e-desktop --test hidden -- --include-ignored`. A 940×680 fixture confirmed folder-first navigation and insertion of a quoted Chinese path containing an at sign. A cold search of 55,000 files kept the draft unsent on Enter and narrowed to one result beyond the first page.
