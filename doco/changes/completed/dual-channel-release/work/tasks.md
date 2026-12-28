# Tasks

- [x] 1.1 Route and validate both Preview sources, with separate signing environments and unchanged Stable routing.
  Acceptance: Only protected, exact source refs qualify for Preview and no unqualified run reaches signing.
- [x] 1.2 Guard Preview numbering and publication against rollback and stale retries.
  Dependencies: 1.1
  Acceptance: Plan and publish use published tag commits and never guess on lookup failure or reuse stale numbers.
- [x] 1.3 Verify offline and document rollout and recovery.
  Dependencies: 1.2
  Acceptance: Scoped tests and workflow checks pass; current documentation covers setup, isolation and retry behavior.

- [x] 1.4 Enforce the Preview workspace-version floor and finish qualification artifact retry handling.
  Dependencies: 1.2
  Acceptance: The two sources accept equal or greater signed Windows manifest versions and prevent lower versions before allocation and before drafting. Both qualification uploads accept replacement only when requested by Preview.

- [x] 1.5 Move manual Preview dispatch to protected master only.
  Dependencies: 1.4
  Acceptance: The workflow and shared package/signing check admit protected master and deny the former source; protected version tags still start automatic Preview.

## Verification

- Python distribution suite: 12 tests passed. The new source-admission regression rejected a valid linked source on the baseline, as expected.
- The packager's `check` phase passed for Stable, linked Preview and dispatched Preview against workspace v0.5.0; `check-source` rejected a wrong version before signing. The local draft dry run exercised real manifest signing and verification with generated test keys and intercepted all GitHub writes.
- Actionlint passed for seven affected and dependent workflows with only its known false positive on the documented `concurrency.queue` key filtered. A local dry run evaluated real workflow expressions with synthetic events and checked routing, signing environments and stable package-channel isolation.
- Initial read-only GitHub API checks returned a valid first-Preview tag plan and a known `ahead` comparison. Hosted builds, signing, settings changes and publishing were not run.
- Version-floor follow-up: the allocation and publication regressions failed on the previous review commit and pass in the 12-test distribution suite. The local workflow dry run confirmed that both qualification uploads replace artifacts on Preview reruns only. No remote operations were used for the follow-up.
- Protected-master cutover: the old implementation admitted the former branch and denied master in the updated regression. The 12-test suite, workflow expression dry run, workflow lint and direct packager source checks passed after the change.
