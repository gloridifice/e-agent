# Execution tasks

## Shared foundation

- [ ] 1.1 Establish the service-level baseline and reproducible native probes.
  - Design: [Native evidence](implement.md#native-evidence-obtained-during-planning).
  - Acceptance: Exercise [A and B](specs/continuation.md#acceptance-scenarios) through a disposable service with real process boundaries. Distinguish live attachment, fresh reconstruction and actual native continuation using exact wire calls and model-side markers. Preserve failure examples for the five fresh-only plans. Use `pi_shared`, `codex_native`, `claude_native`, `cursor_native`, `antigravity_native` and [service.rs](../../../../../crates/e-server/tests/dsh_acp/service.rs) as the existing owners; do not duplicate their lifecycle suites.
- [ ] 1.2 Implement guarded candidate selection, seal publication and invalidation.
  - Dependencies: 1.1
  - Acceptance: [C–E](specs/continuation.md#acceptance-scenarios) reject stale writes, old unsealed rows, incompatible scopes, pre-cut candidates after manual compaction and retired or unsettled bindings. Verify an old store and crash between coverage and proof writes. Keep transferable data separate from endpoint authority.
- [ ] 1.3 Route cold activation and return handoff through the same verified preparation path; migrate Pi orchestration.
  - Dependencies: 1.2
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) pass for Pi, including `pi_shared` resume, checkpoints, callback-batches, receipts and parity. Both early and commit-time stale candidates get at most one fresh retry after cleanup. Non-Pi stays fresh until explicitly qualified. Local diagnostics contain bounded reason codes only.

## Independent adapter admission

- [ ] 2.1 Qualify Codex paginated threads first.
  - Dependencies: 1.3
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) through the managed app-server path, including matching and changed revisions, legacy/null revision, long history, tool calls, steering, collaboration, native compaction and model/provider change. Verify no old bridge or permissions survive. Use [loopback.mjs](../../../../../crates/adapters/e-adapter-codex/tests/loopback.mjs) and [shared_routes.rs](../../../../../crates/e-agent/tests/codex_native/shared_routes.rs) as starting points.
- [ ] 2.2 Qualify DSH ACP resume and persisted prefix verification.
  - Dependencies: 1.3
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) with a real `--profile acp` and loopback Messages endpoint. Prove cross-process persistence, exact cwd, valid lifecycle-only suffix, config-only reply, renewed HTTP MCP and reasoning confirmation. Include partial zstd frames, unrecognized events, oversized input, cancellation, missing history and inactive-list semantics. Extend [probe-dsh-acp.py](../../../../../tools/probe-dsh-acp.py) and DSH service checks where appropriate.
- [ ] 2.3 Resolve Claude retention policy and qualify pre-input identity without changing user defaults.
  - Dependencies: 1.1
  - Acceptance: Record maintainer decision on opt-in, storage and deletion. In a disposable home prove the exact resume target or a fail-closed refusal before input, test a deleted/wrong ID and changed guidance, and verify that the SDK's idle-only response cannot falsely qualify a candidate. No production persistence change without approval.
- [ ] 2.4 Admit qualified Claude Code profiles under the approved policy.
  - Dependencies: 1.3, 2.3
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) in `claude_native` with [claude_gateway.rs](../../../../../crates/e-agent/tests/support/claude_gateway.rs), including opt-out, native request/attachment retention, old echoes, UUID and command correlation, prompt snapshots, active work, tool review and current MCP inventory. Leave unqualified versions fresh.
- [ ] 2.5 Qualify Cursor load across isolated preference directories.
  - Dependencies: 1.3
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) with replay fixtures and signed-in Cursor. Show independent preferences, correct workspace and exact replay, idle eligibility, trust refusal, new tool listing and no automatic login. If storage or idle evidence is unavailable, document the missing guarantee and leave the profile disabled.
- [ ] 2.6 Qualify Antigravity load and independent idle evidence.
  - Dependencies: 1.3
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) with replay fixtures and authorized native runs. Show positive idle evidence or keep the current hold. Check foreground-only completion, unresolved/daemon work, wrong workspace, personal OAuth vs no bridge, and history truncation. A held target is not a successful continuation.

## Release evidence

- [ ] 3.1 Verify cross-adapter behavior and synchronize delivered contracts.
  - Dependencies: 2.1, 2.2, 2.4, 2.5, 2.6
  - Acceptance: Publish a per-version matrix for [A–E](specs/continuation.md#acceptance-scenarios), including a return via a different backend for each admitted destination, restart after callback and compaction, negative tests and measured reasons for fresh/held outcomes. Exclude unverified profiles from supported claims. Run relevant scoped checks, architecture checks, formatting and Clippy as described in [verification](implement.md#6-verification-and-documentation-impact). Synchronize each delivered contract at its landing, then check the aggregate documentation and outstanding blockers.

## Verification

Planning evidence only: local CLI versions and help, generated Codex protocol schemas, isolated ACP initialization for DSH, Cursor and Antigravity, DSH closed-session listing and resume, and direct two-process loopback tests for Codex, DSH and Claude Code. Results and limitations are in the [design](implement.md#native-evidence-obtained-during-planning). No service implementation, Rust build, signed-in Cursor/Antigravity acceptance or live model call was performed for this plan. Execution tasks remain open.
