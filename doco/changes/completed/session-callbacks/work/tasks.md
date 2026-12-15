# Execution tasks

- [x] 1.1 Share callback delivery and implement command lifecycle
  - Acceptance: Commands and children share idle, owner-bound delivery and separate admission limits. Native execution, logs, cancellation and task surfaces work.
- [x] 1.2 Add independent startup through the shared registry
  - Acceptance: The user-requested session has its own route and ordinary prompt, with no delegated result.
- [x] 2.1 Verify and synchronize contracts
  - Dependencies: 1.1, 1.2
  - Acceptance: Relevant Rust and companion checks pass and current contracts reflect behavior.

## Verification
- `cargo test -p e-agent --test codex_native -- background` passed with a real service, native fixture and shell processes: deduplication, idle delivery, cancellation, logs, independent admission and no delegated transcript.
- `cargo test -p e-agent --test codex_native -- shared-children` and `cargo test -p e-agent --test pi_shared` passed.
- `cargo test -p e-server --lib active_task_limit_is_shared_across_conversations` passed for independent quotas.
- `node --test crates/e-server/tests/pi_background.test.mjs crates/e-server/tests/pi_managed_targets.test.mjs` passed (three tests).
- `cargo fmt --all --check`, `git diff --check` and `cargo clippy --workspace --all-targets` passed; Clippy emitted existing warnings. No live provider or interactive GUI smoke test.
