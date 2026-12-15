# Execution tasks

- [ ] 1.1 Separate session panel state from tool Preview and movable instances.
  - Design: [implementation](implement.md)
  - Acceptance: Each chat starts with permanent Preview. Stable single ownership, MRU fallback and background selection isolation hold across chat switches.
- [ ] 1.2 Implement terminal launch, transfer, close and cleanup.
  - Dependencies: 1.1
  - Acceptance: Multiple shells can move both ways without replacement. Closing a chat affects only its internal panels, honors busy confirmation and cancellation, and preserves temporary deletion and persistence protections.
- [ ] 1.3 Render and operate the bottom strip and expose both configurable terminal actions.
  - Dependencies: 1.1, 1.2
  - Acceptance: Compact bottom title/add and dynamic tabs, move and close controls, Ctrl+T internal and Ctrl+Shift+T dock work with correct focus, scrolling, collapse, explicit tool clicks and no background activation.
- [ ] 2.1 Verify delivery and synchronize current contracts.
  - Dependencies: 1.3
  - Acceptance: Exercise the above scenarios with scoped tests and fixture checks, run formatting, Clippy and Doco checks, review actual results and update affected current documents.

## Verification
Pending execution.
