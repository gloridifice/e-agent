# Execution tasks

- [x] 1.1 Preserve task labels and real delivery grouping through server and adapter paths
  - Design: [implementation](implement.md)
  - Acceptance: Ready small commands split 16+4, byte and run boundaries hold, child results remain separate, and each named result carries its own ID and name without changing follow-up instructions.
- [x] 1.2 Project confirmed silent outcomes and batch membership into live and saved history
  - Dependencies: 1.1
  - Acceptance: One display-only notice follows consecutive silent batches. Visible replies, tools, errors, cancellation, timeouts and user boundaries follow the approved rules. No notices enter model context.
- [x] 1.3 Render compact groups and localized notices in Desktop and TUI
  - Dependencies: 1.2
  - Acceptance: Separate batches stay visibly distinct; row actions, singletons and replay retain their behavior.
- [x] 2.1 Verify behavior independently and synchronize current contracts
  - Dependencies: 1.3
  - Acceptance: Record scoped service checks, actual Desktop and TUI observations including replay, and applicable Doco checks. Report any unverified paths explicitly.

## Verification
- `cargo test --locked -p e-agent --test pi_shared -- callback-batches` passed: names and escaping, 16+4, formatted byte cutoff, nonzero exit, blank/visible/tool/failure/abort, user boundaries, paged replay, and exclusion from export and model context.
- The `pi_shared` `receipts` and `interrupt` checks and `codex_native` `callback-delegation` passed. Pi companion receipt, background command and managed target tests passed with Node.
- `cargo test --locked -p e-server --features lan --lib callback_reservation_does_not_cross_runs_children_or_epochs` and the LAN `history_keeps_page_bounds_and_outcomes_without_local_authority` check passed.
- Desktop `callback_spacing_follows_delivery_boundaries_without_folding` and TUI `callback_returns_are_resizable_rows_separated_only_at_batch_boundaries` passed.
- Workspace formatting, default-target and Desktop/server Preview/LAN Clippy, Node syntax checks, and `doco check callback-batches` passed. Clippy reported existing warnings. The iOS dependency graph passed; iOS was not built or exercised.
- Current contracts are synchronized. Independent TUI acceptance used [the loopback procedure](../../../../guides/testing.md#callback-batch-rendering) in a private Windows PTY. English and Chinese live/replay checks showed 16 + 4 rows with one blank line between deliveries, one silent notice and a later visible reply. The runner now stages matching binaries away from Cargo profile markers.
- Independent hidden Windows Desktop loopback: two sends and 40 approved synthetic commands produced ordered 16 + 4 batches twice. Reopening through the sidebar required no further admissions. Log affordances were visible; launching an external log viewer was not tested. The first review found empty copy actions for whitespace-only replies. The extended Desktop spacing test passed after filtering these rows. Independent visual recheck verified the blank actions were gone live and on replay and visible replies retained copy actions. A 3.034 s probe once missed the fixture's 1.5 s window (16 + 3 + 1). Keeping the simulated parent busy for the probe budget reproduced 16 + 4 twice with no replay admissions. Hidden QA used a temporary offline-only allowlist of exact probes, not a production change. No hosted model or older database upgrade was exercised.
