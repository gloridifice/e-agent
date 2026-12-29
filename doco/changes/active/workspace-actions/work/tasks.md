# Execution tasks

- [x] 1.1 Implement the action file and workspace state described in [the design](implement.md).
  - Acceptance: Edits update valid actions in order, invalidate changed grants and never orphan active runs.
- [x] 1.2 Register the read-only parent help tool.
  - Acceptance: Shared bindings expose the reference and example without any process or file authority.
- [x] 2.1 Integrate managed PTY lifetime and inspectable output.
  - Dependencies: 1.1
  - Acceptance: Report real exits, isolate worktrees and keep jobs alive independently of chat and output tabs.
- [x] 2.2 Add the composer controls, confirmation and overflow.
  - Dependencies: 2.1
  - Acceptance: Check the three states, first-use approval, reload, stop and narrow layout in Desktop.
- [x] 3.1 Verify the workflow and synchronize current contracts.
  - Dependencies: 1.2, 2.2
  - Acceptance: Check scoped tests, native interactions, formatting, Clippy, Doco and current architecture/specs.

## Verification

- 1.1, 2.1: A disposable Windows hidden fixture (two local conversations, 1500 × 1000) started a real foreground PowerShell job, switched conversations, removed the active definition, then clicked Stop. Verified the original PID exited and the retired button disappeared. A build wrote the configured environment value in its relative working directory. Changing only the environment requested a new review. A separate run checked cleanup on Desktop exit.
- 1.1, 2.1: `cargo test --locked -p e-desktop --bin e-desktop -- ui::terminal::tests pty::` passed all eight tests, including stale review rejection and retained process control after panel closure. Hidden Windows runs confirmed that closing the output tab left PowerShell and its child alive. Clicking Stop in the resized composer terminated both PIDs. Quitting Desktop with a running process also terminated both.
- 1.2: `cargo test --locked -p e-agent --test codex_native -- shared-children` passed, including the managed MCP reference and rejection of a command argument.
- 2.2: In the Windows hidden fixture at 125% scale, observed the idle, running and hover-to-stop icons at 1500 × 1000. At 900 × 680, the overflow menu kept the configured order and keyboard selection opened the correct review. Cancel was the default. After fixing right-click handling and wrapping, a long path wrapped in the review and right-click showed the command output without the composer context menu. A process exiting with code 3 returned to idle and displayed a failure notification.
- 3.1: `cargo build --locked -p e-desktop --bin e-desktop`, `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets` (existing warnings), `git diff --check` and `doco check workspace-actions` passed. Rechecked a broken TOML header in the hidden fixture; the toast showed the file, line and missing delimiter. Updated current architecture and the configuration, interaction, presentation and parent tool contracts. No macOS, Linux or live model acceptance was run.
