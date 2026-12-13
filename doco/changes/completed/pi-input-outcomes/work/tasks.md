# Execution tasks

- [x] 1.1 Reconcile Pi local handling
  - Design: [implementation](implement.md)
  - Acceptance: The next ordinary prompt completes; unrelated settlement cannot clear the original.

- [x] 2.1 Qualify command dispatch
  - Dependencies: 1.1
  - Acceptance: Unknown input does not reach RPC prompt; known extension commands and skills still work.

- [x] 3.1 Verify shared behavior and synchronize contracts
  - Dependencies: 2.1
  - Acceptance: Relevant Pi tests pass and evidence covers the observable outcomes.

## Verification
- `cargo test -p e-agent --no-default-features --test pi_shared` passed. Before the fixes, the controls fixture stalled after confirmed no-run settlement and accepted an undiscovered slash command. With execution-time validation disabled, a command removed by reload reached `Dispatched`. The repaired fixture exercises the queued successor, durable history, direct and temporary Records, both skill spellings, catalog replacement and steering.
- `cargo test -p e-server --lib -- live_transcript::tests backends::pi::adapter` passed (54 tests). Missing, foreign, unconfirmed and duplicate evidence cannot release a delivery; confirmed local handling closes it without saving an empty conversation. Failed discovery clears stale names.
- `cargo test -p e-tui --no-default-features --lib -- shared_native_commands shared_records_preserve shared_local_macros` passed (3 tests). `cargo fmt --all --check` and `git diff --check` passed.
- Checked dispatch and expansion rules against installed Pi 1.10.0 source. Tests used local fixtures, not a provider or PTY. Terminal acceptance is separate.
