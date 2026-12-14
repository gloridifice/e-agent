# Execution tasks

- [x] 1.1 Implement context, agent marks and slash-new behavior
  - Acceptance: Match TUI usage and preserve busy tabs, history and route.
- [x] 1.2 Implement output link gestures
  - Acceptance: Copy targets and open supported destinations without breaking selection.
- [x] 1.3 Implement queue and child surfaces
  - Acceptance: Fixed ordered rows, safe edit, no idle queue flash, timed children and settled summaries.
- [x] 2.1 Integrate and verify the desktop and service
  - Dependencies: 1.1, 1.2, 1.3
  - Acceptance: Check paired builds, focused regressions and current contracts.

## Verification
Verification: `cargo test --locked -p e-desktop --bin e-desktop -- ui::menus::settings::shortcuts::tests live:: content::` passed 27 tests, including idle replacement, busy preservation, context updates, queue projection and link gestures. The two scoped e-tui usage and status tests passed. `cargo test --locked -p e-agent --test codex_native` passed queue edits, child snapshots and native handoff. Paired desktop/service debug build, workspace formatting and Clippy passed (existing warnings). A native fixture window confirmed the Pi icon, link decorations, bottom composer and summary. Live OS file launches and manual queue editing were not exercised.
