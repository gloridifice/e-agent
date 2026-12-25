# Execution tasks

- [x] 1.1 Route eligible callbacks through native steering.
  Acceptance: Active Pi and Codex parents receive supported results without ending the run; idle and unsupported paths still work.
- [x] 1.2 Verify delivery and synchronize contracts.
  Dependencies: 1.1
  Acceptance: Scoped checks cover correlation and scheduling; current documents reflect delivered behavior.

## Verification
Verification: `cargo test --offline -p e-server --lib shared_session::actor::recovery::tests` (10 passed), `--lib callback_reservation` (passed); `cargo test --offline -p e-agent --test pi_shared --` scenarios `callback-batches`, `interrupt`, `steering`, `callback-delegation` and `--test codex_native --` scenarios `callback-delegation`, `shared-steering` passed with native protocol fixtures. The active Pi scenario requires a user steer after callback entry to finish the parent run. `cargo fmt --all --check` passed and scoped Clippy completed with warnings. Independent Terra review passed after correcting local non-write fallback and subsequent user steering. StopMain fallback was reviewed, not separately exercised against a live provider.
