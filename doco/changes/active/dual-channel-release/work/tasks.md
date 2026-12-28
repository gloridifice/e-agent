# Tasks

- [x] 1.1 Route and validate both Preview sources, with separate signing environments and unchanged Stable routing.
  Acceptance: Only protected, exact source refs qualify for Preview and no unqualified run reaches signing.
- [x] 1.2 Guard Preview numbering and publication against rollback and stale retries.
  Dependencies: 1.1
  Acceptance: Plan and publish use published tag commits and never guess on lookup failure or reuse stale numbers.
- [x] 1.3 Verify offline and document rollout and recovery.
  Dependencies: 1.2
  Acceptance: Scoped tests and workflow checks pass; current documentation covers setup, isolation and retry behavior.

## Verification

- Python distribution suite: 12 tests passed. The new source-admission regression rejected a valid linked source on the baseline, as expected.
- The packager's `check` phase passed for Stable, linked Preview and dispatched Preview against workspace v0.5.0; `check-source` rejected a wrong version before signing. The local draft dry run exercised real manifest signing and verification with generated test keys and intercepted all GitHub writes.
- Actionlint passed for seven affected and dependent workflows with only its known false positive on the documented `concurrency.queue` key filtered. A local dry run evaluated real workflow expressions with synthetic events and checked routing, signing environments and stable package-channel isolation.
- Read-only GitHub API checks returned a valid first-Preview tag plan and a known `ahead` comparison. Hosted builds, signing, settings changes and publishing were not run.
