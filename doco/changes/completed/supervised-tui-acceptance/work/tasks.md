# Execution tasks

- [x] 1.1 Build PTY lifecycle and evidence
  - Design: [implementation](implement.md)
  - Acceptance: Rendered frames, bounded failure, isolated child cleanup and external read-only inspection work.

- [x] 2.1 Exercise multiple agents and audit regressions
  - Dependencies: 1.1
  - Acceptance: Real e and native agent processes respond to terminal actions. Selected runs and combined checks have explicit outcomes.

- [x] 3.1 Run merged acceptance and document the workflow
  - Dependencies: 2.1
  - Acceptance: Repeat the gate, inspect artifacts and record actual results and unsupported environments.

## Verification
- 1.1: A separate `observe.mjs --module dsh-tui --frames --follow` process received approval, denial and final run status during a combined DSH and Pi route run. Replay of a pre-fix Pi command failure returned 1 and included the failure frame. Deliberate cancellation and deadline expiry after startup both produced failure frames and removed the temporary homes.
- 2.1: The PTY exposed an additional real-input macro regression (doco:macro-suggestion-dispatch). The command and handled-input scenarios reproduced the original failures, then passed against the merged Pi changes together with the route and IPC checks. Native Codex and both ACP fixture terminals also passed selected runs.
- 3.1: On Windows with Node 24, Pi 1.10.0 and Codex 0.173.0, two consecutive default runs at clean revision 22ce41f passed the build and all 15 modules without skips. Runs e-accept-7Ld30e and e-accept-RR8UBx contained 49 and 48 readable frames. Both summaries agreed with their event streams. All 28 recorded client and server PIDs exited and no temporary PTY homes remained. Each run passed 113 Bridge tests, both sync checks, 12 architecture, 31 keyboard and 57 rendering tests plus the four protocol suites. Workspace formatting and Clippy passed with lint warnings. The testing guide documents selection, supervision and remaining manual gates. No hosted inference, native Antigravity, deployed DSH, non-Windows, physical terminal or hosted CI run was performed.
