# Execution tasks

- [x] 1.1 Separate persistent intent from telemetry
  - Design: [implementation](implement.md)
  - Acceptance: Attachment during temporary use reports stable intent and leaves live model visible.

- [x] 2.1 Verify late-client sending
  - Dependencies: 1.1
  - Acceptance: Regression observes baseline routing and preserves explicit routes. Run scoped tests and review contract impact.

## Verification
- `cargo test -p e-agent --test pi_shared -- controls` reproduced the wrong native destination (`compact-model high`) before the fix. After the fix the expired-cursor snapshot still shows the live override, but the new controller sends on `fixture-model off` after restoration and can explicitly select `compact-model high`. Direct native route changes and the restoration barrier passed in the same fixture.
- `cargo test -p e-agent --test pi_shared -- queue`, `cargo test -p e-agent --test pi_shared -- steering`, `cargo test -p e-agent --test codex_native -- shared-routes` and `cargo fmt --all --check` passed.
- Reviewed attachment, replay, branch, retirement and private selection paths. Clarified the shared route contract in the runtime spec; IPC and storage formats are unchanged.
