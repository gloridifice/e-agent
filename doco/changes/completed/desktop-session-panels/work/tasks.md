# Execution tasks

- [x] 1.1 Separate session panel state from tool Preview and movable instances.
  - Design: [implementation](implement.md)
  - Acceptance: Each chat starts with permanent Preview. Stable single ownership, MRU fallback and background selection isolation hold across chat switches.
- [x] 1.2 Implement terminal launch, transfer, close and cleanup.
  - Dependencies: 1.1
  - Acceptance: Multiple shells can move both ways without replacement. Closing a chat affects only its internal panels, honors busy confirmation and cancellation, and preserves temporary deletion and persistence protections.
- [x] 1.3 Render and operate the bottom strip and expose both configurable terminal actions.
  - Dependencies: 1.1, 1.2
  - Acceptance: Compact bottom title/add and dynamic tabs, move and close controls, Ctrl+T internal and Ctrl+Shift+T dock work with correct focus, scrolling, collapse, explicit tool clicks and no background activation.
- [x] 2.1 Verify delivery and synchronize current contracts.
  - Dependencies: 1.3
  - Acceptance: Exercise the above scenarios with scoped tests and fixture checks, run formatting, Clippy and Doco checks, review actual results and update affected current documents.

## Verification
- `cargo test --locked -p e-desktop` passed 80 of 81 tests. The existing `pty::cmd_with_mixed_path_separators_stays_interactive` timed out waiting for EOF both here and on an isolated checkout of 7ef6a32. The same test also timed out in isolation and in a serial run. No PTY test or implementation change was made. With that baseline failure excluded all 80 passed, including GPUI fixtures with Windows shells covering input, selection, MRU, collapse, transfer of shell state, ownership, failed detach, confirmation, temporary deletion and persistence.
- `cargo test --locked -p e-frontend key_mapping` passed. `cargo fmt --all --check`, `cargo build --locked -p e-desktop` and `cargo clippy --all-targets` passed; Clippy warnings were outside the changed crates.
- Windows `e-desktop --mock --state-dir <disposable directory>`: checked compact and populated bottom strips, add, explicit tool selection, both shortcuts, moving the same PowerShell PID into a dock and then a different conversation, and closing that chat with two internal shells while a dock shell stayed alive. Reviewed architecture, presentation, interaction, keyboard and style contracts; the existing storage exclusion remains unchanged.
