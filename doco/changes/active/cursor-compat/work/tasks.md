# Delivery tasks

- [x] 1.1 Qualify official native Windows distribution and unauthenticated ACP startup.
  Acceptance: [Native launch](specs/cursor.md#native-launch), version/platform evidence, no login/account traffic.
- [x] 1.2 Implement isolated bounded Cursor ACP worker and native route, approval and interrupt policy.
  Dependencies: 1.1
  Acceptance: [Native launch](specs/cursor.md#native-launch) and [Owned runs](specs/cursor.md#owned-runs), exercised through 2.3.
- [x] 2.1 Integrate lazy activation, handoff, recovery and history, IPC 35 and schema 18.
  Dependencies: 1.2
  Acceptance: [Shared ownership](specs/cursor.md#shared-ownership), storage migration and original architecture checks.
- [x] 2.2 Wire CLI/configuration, both native pickers, route choices and model preferences.
  Dependencies: 2.1
  Acceptance: [Shared ownership](specs/cursor.md#shared-ownership), meaningful relevant frontend and CLI checks; default unchanged.
- [x] 2.3 Verify the real service with a hermetic peer, including negative cases and cleanup.
  Dependencies: 2.1
  Acceptance: End-to-end evidence for same-session multi-turn, streaming, approvals, cancellation, auth/unsupported failures, process cleanup and durable history. Update current docs, review contracts, run Doco, formatting and scoped Clippy.
- [ ] 2.4 Handle workspace trust during activation and handoff via the shared service and both frontends. Synchronize IPC and current contracts.
  Dependencies: 2.2, 2.3
  Acceptance: [Explicit workspace trust](specs/cursor.md#explicit-workspace-trust), including scoped consent, refusal, stale decisions, single dispatch and native persistence.
- [ ] 3.1 Verify genuine authorized Cursor work and complete semantic acceptance.
  Dependencies: 2.4
  Acceptance: Actual authorized Cursor staged workspace and isolated native account verify authenticated new session, successive prompts with context, streaming, genuine tool/permission behavior, exact advertised model when selectable, honest stop and native cleanup. No fixture substitution.

## Verification

- 1.1: [Official Windows x64 archive](https://github.com/agentclientprotocol/registry/blob/main/cursor/agent.json), `2026.12.14-b001b4d`, native bundled runtime from TEMP only. The CLI reported no login. Direct ACP initialization returned v1 and `cursor_login`; new session returned authentication-required code `-32000`. The official binary launch through the actual service also reported the sanitized missing-authentication failure (`cargo test -p e-agent --test cursor_native -- --native-unauthenticated` with only the scoped native launcher path selected). No browser, login or account work was requested. Other registry platforms were not executed.
- 1.2, 2.1, 2.3: `cargo test -p e-agent --test cursor_native` passed nine hermetic service/CLI cases. Coverage includes admission independent of queue acknowledgment, stale-session filtering, stream/tool ordering, approval and denial, unsupported callbacks and questions, live model verification, cancellation fencing, two-way handoff, process-tree cleanup, paged history and fresh reopen, explicit recovery without replay, four rejected startup paths, detached-tool uncertainty and sanitized in-band diagnostics. The Codex peer in the handoff case is also hermetic.
- 2.1: `cargo test -p e-server --test architecture` passed 12 tests including cycle detection and backend isolation. `cargo test -p e-server --lib detached_catalog` and `cargo test -p e-server --lib failed_tool_upgrade_rolls_back_earlier_steps` passed one each, covering preserved catalog rows, reserved names, constraints and legacy rollback.
- 2.2: `cargo test -p e-tui --lib model` passed 48; scoped Desktop `shared_history_takeover_and_rejection_without_native_activation` passed one, including loading a cached model and mapping selection to Cursor IPC. The CLI case covers `e cursor --help`.
- 2.3: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets` (warnings outside this change), `git diff --check` and `doco check cursor-compat` passed. Current contracts were synchronized and reviewed against source and test evidence.
- 3.1 preflight: the installed Windows Cursor Agent `2026.12.15-99da7c2` negotiated ACP v1 with `cursor_login`. The Grok Build aliases advertised only `grok.com`. With a disposable credential-free profile, the real service reported the expected sanitized Cursor authentication rejection. No `authenticate` request or prompt was sent.
- 3.1 native profile: with authorized native credential maintenance, the isolated service attached a detached conversation but the first send failed during setup. A prompt-free native probe confirmed that the ACP session creation request returned `-32600` for missing workspace trust. No model prompt was sent and no trust settings were changed. This does not establish whether inference is available.
