# Execution tasks

- [x] 1.1 Implement [bounded reconciliation](implement.md) in Pi and dispatch.
  - Acceptance: One enqueue, three checks at most, isolated late replies, safe quarantine and same-run continuation.
- [x] 1.2 Handle skipped input and results in the actor and storage.
  - Dependencies: 1.1
  - Acceptance: Notice, no replay, queryable results and no residual scheduling fence.
- [x] 2.1 Verify behavior and synchronize current contracts.
  - Dependencies: 1.2
  - Acceptance: Scoped peer, service and isolated Pi checks, formatting and Doco validation.

## Verification
- Before the fix, the dispatch peer timed out waiting for the first check and the companion rejected a check. After the fix, `node --test` passed for the Pi companion's steering.test.mjs suite.
- `cargo test --locked -p e-adapter-pi --test dispatch -- dispatch_steer dispatch_stop dispatch_still_rejects dispatch_installed_pi_consumes_and_redacts --include-ignored --test-threads=2` passed (8). Used the installed Pi package, a disposable profile and a loopback model. Advanced Tokio time, not the wall clock. Verified model requests and native history exclude expired and withdrawn text.
- `cargo test --locked -p e-agent-adapter --test dispatch` passed (20); `cargo test --locked -p e-agent-kernel --test operation_gate` passed (3).
- `cargo test --locked -p e-server --lib -- steer long_native_results_wait_for_settlement_without_replay callback_reservation stop_overtakes_withdrawal` passed (5). `cargo test --locked -p e-agent --test pi_shared -- steering` and the `callback-batches` scenario passed.
- `cargo test --locked -p e-agent-store --features host --lib -- shared_route_v11_survives_upgrade delegated_history_survives_reopen contention::` passed (5). No user database was used.
- Runtime, interaction and storage specs updated. `cargo fmt --all --check`, `git diff --check` and `doco check pi-steering-reconciliation` passed. Locked all-target Clippy for the six touched packages passed with unrelated warnings. No hosted provider or full workspace suite. Kept active by request.
