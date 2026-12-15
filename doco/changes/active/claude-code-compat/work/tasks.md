# Tasks

- [ ] 1.1 Implement symbolic backend identity, attach/activation, shared route eligibility and storage compatibility.
  Acceptance: [Lifecycle](specs/native-claude.md#lifecycle) and [Selection](specs/native-claude.md#selection).
- [ ] 1.2 Implement bounded native streaming, tool decisions, error and cancellation handling.
  Dependencies: 1.1
  Acceptance: [Native stream](specs/native-claude.md#native-stream) and [Permissions](specs/native-claude.md#permissions).
- [ ] 2.1 Surface Claude Code in terminal and desktop and update current contracts.
  Dependencies: 1.1, 1.2
  Acceptance: [Selection](specs/native-claude.md#selection); unknown backend names do not select Claude Code or another provider.
- [ ] 3.1 Verify deterministic IPC and real CLI loopback acceptance independently.
  Dependencies: 1.2, 2.1
  Acceptance: [Acceptance scenarios](specs/native-claude.md#acceptance-scenarios) except the authenticated-provider scenario; focused frontend, migration, architecture, formatting and Clippy checks pass.
- [ ] 3.2 Verify authenticated provider acceptance using isolated explicitly authorized credentials.
  Dependencies: 3.1
  Acceptance: Authenticated provider scenario in [Acceptance scenarios](specs/native-claude.md#acceptance-scenarios).
- [ ] 4.1 Review delivery against design, behaviors and current documents before completion.
  Dependencies: 3.1, 3.2
  Acceptance: Semantic review and `doco check claude-code-compat` pass; no outstanding acceptance blockers.
