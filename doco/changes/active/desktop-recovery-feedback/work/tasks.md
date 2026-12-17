# Execution tasks

- [x] 1.1 Repair dock visibility, trust sizing and tool Preview.
  - Acceptance: At minimum size selected tabs and actions remain visible, manual scroll is possible, Read metadata is not repeated and failed output reaches 4.5:1 on Ferra.
- [x] 1.2 Separate results, errors, cancellations and replay.
  - Acceptance: No unread result on unanswered failure or cancellation, no false pending action, no repeated delivery explanation or replay clock. Preserve recovery and actual decisions.
- [x] 1.3 Recover private desktop drafts.
  - Acceptance: Isolated restart restores editable unsent text and eligible references without replacing newer input, replaying sends or retaining empty checkpoints.
- [x] 2.1 Verify and update current contracts.
  - Dependencies: 1.1, 1.2, 1.3
  - Acceptance: Review hidden fixture evidence and scoped tests, formatting, Clippy and Doco results against the [design](implement.md).

## Verification

- Reviewed three hidden fixture runs at 200% scale, including 1120 × 760. The first run exposed a clipped trust editor. After adjusting the layout, both actions and the editor fit. Manual scrolling stayed put until selection. The stock build repeated the tab checks. A temporary fixture driver supplied structured failure and trust events, not live authorization. Failed output measured 6.19:1 against Ferra's background.
- 30 scoped desktop tests passed, including replay, held queues, turn outcomes, trust cancellation, Preview and an isolated three-window close/reopen sequence with newer edits and matching acceptance. The separate fixture preference test fails on the baseline event-order assumption (Usage between Models and Efforts); left unrelated preferences unchanged.
- Workspace formatting, Clippy with existing warnings, locked desktop build and Doco mechanical validation passed. No live model or native service restart was exercised. The change remains active for integration.
