# Execution tasks

- [x] 1.1 Unify target qualification
  - Design: [implementation](implement.md)
  - Acceptance: Schema, capability reporting and admission agree for enabled and disabled routes.

- [x] 2.1 Verify parent contracts
  - Dependencies: 1.1
  - Acceptance: Default tool behavior and experimental policy cases have test evidence and current documentation.

## Verification
Verification: Passed offline on Windows:
- `cargo test -p e-agent --test codex_native -- shared-children`: default MCP schema, capability list, rejection of DSH and successful Codex admission.
- `cargo test -p e-agent --test pi_shared`: opted-in Pi launch targets, missing DSH executable reported and rejected, manual DSH refused, and successful Codex delegation.
- `node --test` on `crates/e-server/tests/pi_managed_targets.test.mjs`: Pi tool registration and reload with both target sets.
- `cargo test -p e-agent --test antigravity_native -- managed`: opted-in MCP schema and managed child delivery.
- `cargo test -p e-server --test dsh_acp`, `cargo test -p e-server --test architecture -- server_production_modules_are_acyclic_and_isolated`, `cargo fmt --all --check` and `git diff --check` passed. No live providers were used.
