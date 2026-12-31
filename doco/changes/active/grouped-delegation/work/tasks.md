# Execution tasks

- [x] 1.1 Implement atomic grouped admission and return settlement
  - Design: [implementation](implement.md)
  - Acceptance: Confirmed outcomes become eligible together. Reopen preserves a proven-unsent settled group and does not offer an incomplete group or replay an attempt. Claims and discard do not split a group.

- [x] 2.1 Expose the shared tool, qualify delivery and update the contracts
  - Dependencies: 1.1
  - Acceptance: Pi and MCP admit the same arguments, return one ordered group, and preserve immediate legacy delivery. Run focused tests and repository checks.

## Verification

- `cargo test --locked -p e-agent-store --lib storage::tests::returns`: capacity, ordered settlement, handoff, discard, reopen, and attempt fences passed.
- `cargo test --locked -p e-server --test architecture`: 13 checks passed. The scoped `callback_reservation_does_not_cross_runs_children_or_epochs` test also passed.
- `cargo test --locked -p e-agent --no-default-features --test codex_native -- grouped-delegation` and `-- callback-delegation`: MCP group and legacy delivery passed, including cancellation, native startup rejection, independent delivery, and call identity.
- `cargo test --locked -p e-agent --no-default-features --test pi_shared -- callback-batches`: Pi grouped child receipts and existing command callbacks passed. The [Pi companion forwarding checks](../../../../../crates/e-server/tests/pi_managed_targets.test.mjs) passed with `node --test`.
- Workspace formatting, `git diff --check`, default-member and server/store `cargo clippy --locked --all-targets` passed (nonblocking Clippy warnings).
- Native-protocol fixtures used isolated state and executables. Installed CLIs, hosted inference and rendered frontends were not exercised.
