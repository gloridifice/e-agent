# Execution tasks

- [x] 1.1 Build PTY lifecycle and evidence
  - Design: [implementation](implement.md)
  - Acceptance: Rendered frames, bounded failure, isolated child cleanup and external read-only inspection work.

- [x] 2.1 Exercise multiple agents and audit regressions
  - Dependencies: 1.1
  - Acceptance: Real e and native agent processes respond to terminal actions. Selected runs and combined checks have explicit outcomes.

- [ ] 3.1 Run merged acceptance and document the workflow
  - Dependencies: 2.1
  - Acceptance: Repeat the gate, inspect artifacts and record actual results and unsupported environments.

## Verification
- 1.1: A separate `observe.mjs --module dsh-tui --frames --follow` process received approval, denial and final run status during a combined DSH and Pi route run. Replay of a pre-fix Pi command failure returned 1 and included the failure frame. Deliberate cancellation and deadline expiry after startup both produced failure frames and removed the temporary homes.
- 2.1: The PTY exposed an additional real-input macro regression (doco:macro-suggestion-dispatch). The command and handled-input scenarios reproduced the original failures, then passed against the merged Pi changes together with the route and IPC checks. Native Codex and both ACP fixture terminals also passed selected runs.
