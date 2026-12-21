<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-17T15:18:53Z completed-at=2026-12-21T08:17:31Z archived-at=2026-12-21T08:17:38Z -->
# desktop-preview-privacy

## Purpose
Automatic tool Preview can expose the very details hidden in a protected activity label. Keep these details private until explicitly revealed and make the live activity and delegated work indicators easier to follow.

## Scope and acceptance
In native Desktop, mask the entire Preview of service-marked sensitive tools by default. Show blocks instead of selectable text and omit copy until a click reveals the current tool. Changing selection must mask it again. A persistent setting can turn masking off without changing the service, transcript labels or storage of snapshots. Keep ordinary previews unchanged. Align Responding with tool activity without making it a Preview target. Connect sidebar agents with thin, rounded Bark branches and show smaller branch names without icons. Keep the parent worktree count and icon. Verify selection, hover, masking and preference persistence in isolated fixtures.

## Result
Desktop masks sensitive tool Preview by default, reveals only the selected item on request and offers a persisted opt-out. The responding indicator and delegated sidebar use the revised activity hierarchy.

Verification: A hidden Windows fixture at 1500 × 1000 and 125% scale showed the masked Preview without a copy control, revealed the synthetic content on click, showed an ordinary Preview on selection and masked the protected item again after reselecting it. A separate fixture showed the child branches, worktree count and hover actions; both processes remained hidden. The isolated `legacy_appearance_defaults_and_independent_preferences_round_trip` test passed for the default and persisted opt-out. `cargo fmt --all --check` passed.
