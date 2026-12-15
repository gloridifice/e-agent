# Tasks

- [x] 1.1 Implement symbolic backend identity, attach/activation, shared route eligibility and storage compatibility.
  Acceptance: [Lifecycle](specs/native-claude.md#lifecycle) and [Selection](specs/native-claude.md#selection).
- [x] 1.2 Implement bounded native streaming, tool decisions, error and cancellation handling.
  Dependencies: 1.1
  Acceptance: [Native stream](specs/native-claude.md#native-stream) and [Permissions](specs/native-claude.md#permissions).
- [x] 2.1 Surface Claude Code in terminal and desktop and update current contracts.
  Dependencies: 1.1, 1.2
  Acceptance: [Selection](specs/native-claude.md#selection); unknown backend names do not select Claude Code or another provider.
- [x] 3.1 Verify deterministic IPC and real CLI loopback acceptance independently.
  Dependencies: 1.2, 2.1
  Acceptance: [Acceptance scenarios](specs/native-claude.md#acceptance-scenarios) except the authenticated-provider scenario; focused frontend, migration, architecture, formatting and Clippy checks pass.
- [ ] 3.2 Verify authenticated provider acceptance using isolated explicitly authorized credentials.
  Dependencies: 3.1
  Acceptance: Authenticated provider scenario in [Acceptance scenarios](specs/native-claude.md#acceptance-scenarios).
  Blocked: No explicitly authorized isolated hosted endpoint and test credential were supplied.
- [ ] 4.1 Review delivery against design, behaviors and current documents before completion.
  Dependencies: 3.1, 3.2
  Acceptance: Semantic review and `doco check claude-code-compat` pass; no outstanding acceptance blockers.

## Verification

- `cargo test --locked -p e-agent --no-default-features --test claude_native`: deterministic service/stdio pass. Covers detached startup, queued cross-agent handoff in both directions with an exact route on return, replay replacement snapshot, two one-time review outcomes, unsupported consent and commands, interrupt acknowledgment versus terminal settlement, process-tree cleanup, persistence and cold application handoff. Six negative cases cover missing executable, model mismatch, wrong replay, malformed framing, process loss and auth failure.
- Same target with `-- --real-claude <absolute-path-to-claude>`: Windows native Claude Code 2.1.185 pass with loopback Anthropic Messages responses. Five requests across four turns include native file review, retained context after an exact model change, interruption before the input replay, continued operation and a separate isolated unauthenticated attempt that did not call the gateway. The test did not use a hosted provider or real credential.
- `cargo test --locked -p e-server --test architecture`: 12 passed. `cargo test --locked -p e-server --lib storage::tests`: 14 passed. TUI `detached_picker_selects_claude_without_a_model_directory` and desktop `desktop_discovery_offers_claude_without_live_metadata`: one test passed each.
- Workspace `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets` (existing warnings), `git diff --check` and `doco check claude-code-compat` passed. Reviewed delivered contracts against current docs; final acceptance still depends on 3.2.
