# Execution tasks

- [ ] 1.1 Implement session-wide interruption and driver support
  - Acceptance: Controller can stop queued, native and child work without starting a follow-up.
- [x] 1.2 Separate row actions from tab closure
  - Acceptance: Stable visible rows and retained view state; busy rows cannot be hidden or deleted.
- [x] 1.3 Combine idle tab closure and sidebar removal
  - Acceptance: Minus hides, trash deletes and the close shortcut follows those actions only when idle. Preserve tab-only closure and panel safeguards.
- [ ] 2.1 Verify behavior and update current contracts
  - Dependencies: 1.1, 1.2, 1.3
  - Acceptance: Scoped regression checks and documentation reflect delivered behavior.

## Verification
- 1.3: `cargo test --locked -p e-desktop -- close_shortcut_keeps temporary_new_preserves_source background_snapshot_and_retirement session_panels temporary_session_delete ui::terminal::tests:: navigation_opens slash_new_preserves` passed (11 tests). Covered idle hide and search, temporary deletion and retry, tab-only closure during work, duplicate stop suppression and terminal safeguards. Updated the desktop interaction contract.
- `cargo test -p e-desktop -- session_panels temporary_new_preserves_source slash_new_preserves navigation_opens background_snapshot_and_retirement session_trace_v1 temporary_session_delete`: eight passed, including close/reopen, state, draft, view, duplicate stop and temporary deletion safeguards.
- `cargo test -p e-agent --test antigravity_native -- shared`: passed; the fixture verifies removal of two waiting submissions and stopping unresolved native work.
- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets` and `git diff --check` passed. Clippy reported warnings.
- Updated architecture and runtime and interaction contracts. Full live parent plus multiple child cancellation and visual hover inspection remain unverified.
