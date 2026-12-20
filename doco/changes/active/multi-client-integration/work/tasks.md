# Integration tasks

- [x] 1.1 Inventory both branches, conflicts and silent compatibility risks.
  - Acceptance: Pin both parents and base, identify competing protocol changes, moved owners, overlapping features and platform limits in [the design](implement.md).
  - Verification: Compared merge-base, log, name-status, changed paths and merge-tree output; inspected the nine conflict paths, projected delivery, catalog and packaging consumers and the incoming visitor evidence. Both tips independently use IPC 52; both pin the same GPUI revision.
- [ ] 2.1 Integrate the pinned multi-client tip and reconcile both sets of contracts.
  - Dependencies: 1.1
  - Acceptance: Two-parent candidate, current documentation, no stale DSH APIs, working Windows feature sets and no lost behavior from either parent. Review renamed and automatically merged consumers as well as conflict markers.
- [ ] 2.2 Verify the integrated candidate locally.
  - Dependencies: 2.1
  - Acceptance: Isolated graphs and locked builds, matching/mixed IPC, scoped storage, handoff, DSH, projection, visitors, Windows Desktop and terminal smoke, packaging and website checks, formatting and Clippy. Record exact evidence and any platform limitations per [the design](implement.md).
- [ ] 3.1 Independently qualify the candidate and integrate into local master.
  - Dependencies: 2.2
  - Acceptance: Independent high-effort QA verifies both parent deltas, behavior and regression coverage, with no outstanding merge regressions; repeat affected checks after fixes. Check both ancestors and clean status after integration. Do not mark Apple hardware or hosted checks as run without evidence.
