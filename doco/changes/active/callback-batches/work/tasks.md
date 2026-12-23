# Execution tasks

- [ ] 1.1 Preserve task labels and real delivery grouping through server and adapter paths
  - Design: [implementation](implement.md)
  - Acceptance: Ready small commands split 16+4, byte and run boundaries hold, child results remain separate, and each named result carries its own ID and name without changing follow-up instructions.
- [ ] 1.2 Project confirmed silent outcomes and batch membership into live and saved history
  - Dependencies: 1.1
  - Acceptance: One display-only notice follows consecutive silent batches. Visible replies, tools, errors, cancellation, timeouts and user boundaries follow the approved rules. No notices enter model context.
- [ ] 1.3 Render compact groups and localized notices in Desktop and TUI
  - Dependencies: 1.2
  - Acceptance: Separate batches stay visibly distinct; row actions, singletons and replay retain their behavior.
- [ ] 2.1 Verify behavior independently and synchronize current contracts
  - Dependencies: 1.3
  - Acceptance: Record scoped service checks, actual Desktop and TUI observations including replay, and applicable Doco checks. Report any unverified paths explicitly.

## Verification
Planning only. Implementation and independent acceptance have not run.
