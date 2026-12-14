# Execution tasks

- [x] 1.1 Add language and settings surfaces.
  - Acceptance: Modal controls and bilingual desktop respect local preferences.
- [x] 1.2 Implement model preference editing and two-column picker.
  - Acceptance: Exact startup and letter edits persist safely; keyboard and pointer selection respect agent identity.
- [x] 2.1 Verify desktop behavior and update current contracts.
  - Dependencies: 1.1, 1.2
  - Acceptance: Run scoped desktop tests, formatting and lint checks; document verification limits.

## Verification

- `cargo build --locked -p e-desktop` and `cargo test --locked -p e-desktop`: passed, 26 tests including isolated preference writes, unavailable models and fixture separation.
- `cargo fmt --all --check` and `cargo clippy --locked --workspace --all-targets`: passed; other crates have existing lint warnings.
- Windows `--mock` with a temporary state directory: checked the modal, immediate language change and English after restart, Escape, column navigation, Tab, row default, lowercase capture and quick switch. Confirmed the open selection did not change when marking the default. Shift-letter input was not independently verified with a physical keyboard. No production config or provider session was used.
