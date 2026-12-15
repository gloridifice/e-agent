# Delivery tasks

- [ ] 1.1 Qualify official native Windows distribution and unauthenticated ACP startup.
  Acceptance: [Native launch](specs/cursor.md#native-launch), version/platform evidence, no login/account traffic.
- [ ] 1.2 Implement isolated bounded Cursor ACP worker and native route, approval and interrupt policy.
  Dependencies: 1.1
  Acceptance: [Native launch](specs/cursor.md#native-launch) and [Owned runs](specs/cursor.md#owned-runs), exercised through 2.3.
- [ ] 2.1 Integrate lazy activation, handoff, recovery and history, IPC 35 and schema 18.
  Dependencies: 1.2
  Acceptance: [Shared ownership](specs/cursor.md#shared-ownership), storage migration and original architecture checks.
- [ ] 2.2 Wire CLI/configuration, both native pickers, route choices and model preferences.
  Dependencies: 2.1
  Acceptance: [Shared ownership](specs/cursor.md#shared-ownership), meaningful relevant frontend and CLI checks; default unchanged.
- [ ] 2.3 Verify the real service with a hermetic peer, including negative cases and cleanup.
  Dependencies: 2.1
  Acceptance: End-to-end evidence for same-session multi-turn, streaming, approvals, cancellation, auth/unsupported failures, process cleanup and durable history. Update current docs, review contracts, run Doco, formatting and scoped Clippy.
- [ ] 3.1 Verify genuine authorized Cursor work and complete semantic acceptance.
  Dependencies: 2.2, 2.3
  Acceptance: Actual authorized Cursor staged workspace and isolated native account verify authenticated new session, successive prompts with context, streaming, genuine tool/permission behavior, exact advertised model when selectable, honest stop and native cleanup. No fixture substitution.
