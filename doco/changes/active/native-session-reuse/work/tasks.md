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

The [planning probes](implement.md#native-evidence-obtained-during-planning) establish protocol capabilities, not service acceptance. Implementation evidence below is scoped to Windows with isolated state, local synthetic endpoints and no hosted inference. No signed-in acceptance or retention approval is implied.

- 1.1, 2.1, 2.2: The [installed CLI service checks](service-evidence.md) passed for the original six-turn `reuse` scenario and `missing` on both adapters, and `truncated` on DSH. This includes two service restarts, an intervening Pi exchange, renewed MCP authority, native IDs, provider records and durable transcript order. These results do not cover the extended Pi return path or the full A–E matrix.
- 1.2: `native_heads_follow_settled_coverage_and_cannot_cross_a_local_cut` and `shared_route_v11_survives_upgrade` passed. They cover identical prompts on distinct bindings, absent proof, unresolved delivery, stale/foreign publication, ordering, reopening after local compaction and an upgraded store without head evidence.
- 1.3: The service passed the Pi `resume`, `checkpoints`, `callback-batches`, `receipts` and `parity` scenarios before the new effective-trust checks. The parity fixture now verifies a retired controller binding cannot cancel a child, while the replacement can consume the previously unsent result exactly once. It retains the recorded producer binding and epoch.
- 2.1: `dispatch_native -- continuation-proof` passed for successful, superseded, timed-out and late replies and shutdown. `workspace_scope_tracks_git_dir_not_head` passed. A verified turn can catch up over bounded superseded reads, not over missing admission or failed verification. The installed CLI returned cold thread metadata for an indexed session after removing its rollout; only the subsequent paginated read rejected the missing file. The service now distinguishes this case from a generic rejection.
- 2.2: The [DSH probe](../../../../../tools/probe-dsh-acp.py) with `--check-resume` passed on 0.2.2-rc.5. Across actual process exit, the stock ACP profile rejected the wrong cwd, listed the inactive exact session, appended only a session/end-seed marker on resume, retained the synthetic read exchange once, confirmed the requested model and disabled thinking, and replaced the old HTTP MCP tool inventory. This is a direct ACP check, not a service test.
- 2.3–2.6: [Qualification results and blockers](qualification.md). The installed 2.1.354 Claude probe reproduced both the missing pre-input identity and the old effective guidance after a changed launch. Keep native persistence off. Cursor and Antigravity lack signed-in storage or idle guarantees.
