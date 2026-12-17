# Execution tasks

- [x] 1.1 Implement typed catalog lookup, argument guidance and safe source edits.
  - Design: [implementation](implement.md)
  - Acceptance: Alias, description, ranking, Unicode, compaction and suffix tests pass.
- [x] 1.2 Implement cancellable project lookup and folder navigation.
  - Dependencies: 1.1
  - Acceptance: Root and scoped results, ignores, invalid paths, cache narrowing and obsolete work are exercised.
- [x] 2.1 Unify completion state, shortcuts, acceptance and hints.
  - Dependencies: 1.1, 1.2
  - Acceptance: Fixture input cannot accidentally dispatch from pending, empty or failed queries, and modified bindings still work.
- [x] 2.2 Render the caret-anchored surface and compact file labels.
  - Dependencies: 2.1
  - Acceptance: The list scrolls, outside clicks reach their target, and current matches, groups, paths and status remain identifiable.
- [x] 3.1 Synchronize current contracts and verify delivery.
  - Dependencies: 2.2
  - Acceptance: Review scoped tests, fixture checks, formatting, lint and Doco validation against the proposal.

## Verification
- Verification: The completion and shortcut fixtures in `cargo test --locked -p e-desktop` cover alias dispatch, source grouping, grapheme spans, quoted paths, directory transitions, cancellation, workspace changes, model suggestions and suffix preservation. GPUI tests exercised marked text, repeat keys, remapped actions, refresh during a click, outside clicks and selection while resizing.
- Verification: An isolated Windows GPUI fixture showed distinct command sources, file paths, search progress, missing directories and atomic label tooltips. Checked Chinese and English layouts, light and dark surfaces, and zoom from 75% to 200%. A tall list kept its selected row in view after a resize.
- Verification: A generated 55,000-file project returned all matches in the count and found the final file after narrowing. Enter during the initial scan kept the draft unchanged. Explicit navigation through an out-of-project Windows junction was rejected, and recursive search omitted its contents.
- Verification: After rebasing onto `7df7e90`, `cargo fmt --all --check` and `cargo clippy --locked --workspace --all-targets` succeeded. Clippy reported existing warnings outside the changed code. The desktop suite passed 120 tests with one manual Release benchmark ignored. The normal desktop and sibling server built together with locked dependencies, and `e-desktop --help` succeeded. Reviewed the interaction and presentation contracts and the desktop style guide. `doco check desktop-completion` passed its structural checks.
