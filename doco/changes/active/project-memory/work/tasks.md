# Tasks

- [x] 1.1 Implement and verify project storage and the automatic migration.
  Acceptance: Legacy rows and hidden Bot ownership survive, with scoped backup, rollback, retry and no repeat conversion.
  Verification: Scoped `e-agent-store` project memory and capacity tests passed on Windows using disposable stores.
- [ ] 2.1 Deliver live local policy, tool registration and context injection.
  Dependencies: 1.1
  Acceptance: Eligible sessions share one project memory; denied roles and stale registrations cannot act, and prompt context is private to the eligible model send.
  Verification: Codex MCP → Pi companion fixture shared facts across Git worktrees; disabling rejected old calls and removed the next binding's tool. Bot reconnect and Pi coordinator fixtures passed. Full visitor, temporary/child and control-transfer acceptance remains open.
- [ ] 3.1 Deliver Desktop settings, onboarding and shared management.
  Dependencies: 2.1
  Acceptance: Both entry points manage the same facts; persisted settings and onboarding choices follow the approved defaults and save rules.
  Verification: Desktop and test targets type-checked. The GPUI setup test passed (Back preserves the draft, failed save does not complete setup, confirmed save precedes draft creation). Settings persistence, lock failure and revocation passed a scoped service test. Rendered workflow acceptance remains open.
- [ ] 4.1 Synchronize contracts and verify integrated behavior with disposable data.
  Dependencies: 1.1, 2.1, 3.1
  Acceptance: Record scoped checks, user workflow evidence, any gaps and #42 integration risks.
  Verification: Current contracts synchronized. Formatting, dependency checks and Clippy ran; no hosted credentials or non-disposable state used. Combined schema v33 adds memory and grouped returns atomically. Local IPC v72 includes memory; grouping needs no additional IPC change. Combined v31/v32 upgrade, rollback, worktree recall, grouped and single Codex delegation, Pi callback and architecture checks passed.
