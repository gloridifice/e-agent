# Execution tasks

- [x] 1.1 Implement durable Bot registration and explicit memory
  - Design: [implementation](implement.md)
  - Acceptance: One saved conversation per project survives reopen; facts and routes survive edits without leakage.

- [x] 2.1 Implement independent task associations
  - Design: [implementation](implement.md)
  - Dependencies: 1.1
  - Acceptance: Reservation and terminal transitions are conditional and durable.

- [x] 3.1 Connect the local catalog endpoint and client
  - Design: [implementation](implement.md)
  - Dependencies: 2.1
  - Acceptance: A matching client can create, update and reload the same local identity without a worker.

- [x] 4.1 Verify delivery and synchronize current contracts
  - Design: [implementation](implement.md)
  - Dependencies: 3.1
  - Acceptance: Run scoped store Bot tests covering migration/reopen, linked worktrees, isolation, correction/forget, route persistence, task deduplication and recovery. Integration owner verifies local IPC and documents it in runtime-and-adapters; update configuration-and-storage for delivered formats.

- [x] 5.1 Upgrade v27 without inferring cancellation or dispatch positions
  - Design: [implementation](implement.md)
  - Dependencies: 2.1
  - Acceptance: Retain original outcomes, receipts, summaries and target navigation separately from new display records. Keep model history and the compact catalog free of display records and summaries respectively.

- [x] 6.1 Persist stable responsibilities and resolve current target metadata
  - Design: [implementation](implement.md)
  - Acceptance: Migrate v28, resolve old work outside recent history and reject stale, unrelated or uncertain continuation.

## Verification
- Integration with reply timestamps uses schema v30 and local IPC 63. All 30 `storage::tests::` cases passed with `host`, including read-only inspection and upgrade of both v26 layouts. An isolated CLI and service probe reproduced the missing Bot tables before the merge and verified read-only access, upgrade and SQLite integrity with the integrated binaries. The `workspace-bot` and `workspace-bot-pi` synthetic service scenarios passed.
- `cargo test --locked -p e-agent-store --features host storage::tests::bot` passed 13 tests on disposable roots. The v28 upgrade retained cancellation, receipt, summary, session ID and route without guessing a label. Work lookup survived reopen and 65 newer records, returned one latest task per target, distinguished roles, and rejected stale predecessors. Local IPC 62 adds responsibility metadata and a generation-scoped Desktop input signal; no LAN protocol change.
- `cargo test --locked -p e-agent-store --features host storage::tests::bot` passed 12 tests. The disposable v27 upgrade preserved the original peer title, stopped outcome, summary and receipt, left user cancellation false, exposed the legacy ID and created no synthetic transcript entries. That run exercised local IPC 61; the visitor protocol was unchanged.
- `cargo test --locked -p e-agent-store --features host storage::tests::bot` passed 11 tests on disposable roots. The v26 migration retained a legacy receipt and summary without inferring success or failure. Two connections raced to confirm the same outcome; exactly one succeeded. Reopen and recovery retained that outcome and marked only the abandoned assignment uncertain.
- Verification: `cargo test -p e-agent-store --features host storage::tests::bot -- upgrade delegated_history_survives_reopen_and_stays_out_of_resume_pages delete_ ordinary_session_observation_does_not_publish_a_coordinator` passed 19 tests on disposable roots. Covered legacy migration, leased reopen, linked Git checkout races, explicit memory limits and isolation, exact routes, deletion guards, task reservation and delivery races, bounded history and explicit recovery. Scoped rustfmt checks and `git diff --check` passed.
- Synchronized the [storage contract](../../../../specs/configuration-and-storage.md#workspace-bots) and [local IPC contract](../../../../specs/runtime-and-adapters.md). Initial catalog validation used IPC 60; the LAN version was unchanged.
- `e-client` local-catalog tests (2), `e-runtime` local IPC tests (7), `e-server` LAN host catalog tests (5) and `e-agent-store` observation tests (3) passed. The isolated client exercised create, watch invalidation, remember, list, selected read and attach by saved ID without a worker. The catalog and observation checks covered ordinary sessions and rejection of exact coordinator IDs. Direct client composition also compiled.
