# Execution tasks

- [x] 1.1 Implement scoped policy and native review handling.
  - Acceptance: Migration fails closed; live policy covers pending parent and ordinary child operations.
- [ ] 1.2 Connect both clients and verify contracts.
  - Dependencies: 1.1
  - Acceptance: Both clients can change defaults and overrides. Run scoped tests and workspace checks; document native limits.

## Verification

1.1: `cargo test -p e-server --lib permission` (3 passed), `cargo test -p e-runtime --lib session_client` (7 passed). The e-agent fixture binaries passed: `pi_shared receipts`, `codex_native permissions`, `codex_native shared-children`, `codex_native background`, `antigravity_native`, `cursor_native`, `claude_native`, `dsh_shared`. The shared ACP fixture checks the missing cwd and a pending approval released by restoring inheritance. Codex covers concurrent parent and child reevaluation and stale answers. `cargo fmt --all -- --check` passed. `cargo clippy -p e-server -p e-runtime --all-targets` passed with warnings; an additional `-D warnings` check stopped on runtime lints. No hosted credentials or live native agents were used.

1.2: Desktop and terminal all-target checks passed. `cargo test --locked -p e-tui --lib settings` (17 passed), `cargo test --locked -p e-tui --lib permissions_command` (1 passed), and `cargo test --locked -p e-desktop --bin e-desktop live::tests::` (8 passed). Hidden Desktop `--mock` at 1500×1000 confirmed a manual override survives changing the default from full to automatic, and restoring inheritance displays automatic. `cargo fmt --all --check` and `cargo clippy --locked --all-targets` passed (Clippy warnings). Independent acceptance pending.
