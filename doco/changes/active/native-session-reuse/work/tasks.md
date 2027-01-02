# Execution tasks

## Revised scope: same-agent recovery only

- [x] 5.1 Restrict restore selection to the latest admitted parent session and keep recording identity separate from qualifying restore.
  - Acceptance: [Selection versus actual switch](specs/continuation.md#b-selection-versus-actual-switch) holds before and after restart, including committed-but-unsent preparation, uncertain delivery, a missing latest head and legacy conversations with multiple saved heads. No older fallback or new persistence policy.
- [ ] 5.2 Replace cross-agent resume expectations in service and Pi fixtures; synchronize delivered contracts only after implementation.
  - Dependencies: 5.1
  - Acceptance: [A and B](specs/continuation.md#acceptance-scenarios) distinguish same-agent cold identity from fresh A → B → A. Check both native input and provider context, including restart after return. Update runtime, interaction and storage contracts where affected. Previous cross-agent results below are historical baseline evidence only.

## Independent baseline checks (not full admission)

- [x] 4.1 Reverify the installed Codex and DSH service baseline.
  - Acceptance: [Eight-turn driver](service-evidence.md) passes for both, including Pi return, missing artifacts and DSH truncation. Report separately from extended profile qualification.
- [x] 4.2 Verify OMP live Stop and cold fallback.
  - Acceptance: An isolated service proves live identity continuity and a separate cold identity with exactly one missing reference; report stock CLI capability evidence separately.
- [x] 4.3 Verify the unqualified service paths.
  - Acceptance: Claude, Cursor and Antigravity reject unsupported restore or use fresh handoff without input duplication; Antigravity loaded-but-unsettled stays held.

## Shared foundation

- [ ] 1.1 Establish the service-level baseline and reproducible native probes.
  - Design: [Baseline and goals](implement.md#baseline-and-goals).
  - Acceptance: Exercise [A and B](specs/continuation.md#acceptance-scenarios) through a disposable service with real process boundaries. Distinguish live attachment, fresh reconstruction and actual native continuation using exact wire calls and model-side markers. Preserve failure examples for all unqualified profiles. Use `pi_shared`, `codex_native`, `claude_native`, `cursor_native`, `antigravity_native` and [service.rs](../../../../../crates/e-server/tests/dsh_acp/service.rs) as the existing owners; do not duplicate their lifecycle suites.
- [ ] 1.2 Verify and close gaps in guarded candidate selection, seal publication and invalidation.
  - Dependencies: 1.1
  - Acceptance: [C–E](specs/continuation.md#acceptance-scenarios) reject stale writes, old unsealed rows, incompatible scopes, pre-cut candidates after manual compaction and retired or unsettled bindings. Verify an old store and crash between coverage and proof writes. Keep transferable data separate from endpoint authority.
- [ ] 1.3 Verify same-agent cold activation and fresh agent changes through the shared preparation path, including Pi orchestration.
  - Dependencies: 1.2, 5.2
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
  - Retention decision: approved default Claude storage for ordinary saved parents only. Deleting e history never deletes native history. Verify identity and effective guidance independently.
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) in `claude_native` with [claude_gateway.rs](../../../../../crates/e-agent/tests/support/claude_gateway.rs), including opt-out, native request/attachment retention, old echoes, UUID and command correlation, prompt snapshots, active work, tool review and current MCP inventory. Leave unqualified versions fresh.
- [ ] 2.5 Qualify Cursor load across isolated preference directories.
  - Dependencies: 1.3
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) with replay fixtures and signed-in Cursor. Show independent preferences, correct workspace and exact replay, idle eligibility, trust refusal, new tool listing and no automatic login. If storage or idle evidence is unavailable, document the missing guarantee and leave the profile disabled.
- [ ] 2.6 Qualify Antigravity best-effort load after confirmed e settlement.
  - Dependencies: 1.3
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) with replay fixtures and authorized native runs. Attempt load when idle status is absent; surface explicit refusals without sending input. Check foreground-only completion, unresolved/daemon work, wrong workspace, personal OAuth vs no bridge, and history truncation. A held target is not a successful continuation.

- [ ] 2.7 Qualify OMP cold continuation independently of live cancellation.
  - Dependencies: 1.3
  - Acceptance: [A–E](specs/continuation.md#acceptance-scenarios) with isolated stock ACP and the service. Distinguish same-session Stop recovery from cold startup. Without durable ordered identity, quiescence and fresh authority evidence, prove fresh reconstruction and record the blocker.

## Four-adapter integration

- [ ] 6.1 Wire ordinary parent restoration for Claude Code, Cursor, Antigravity and OMP through the shared same-agent admission and settlement checks.
  - Dependencies: 5.1
  - Acceptance: Verify exact identity, no repeated history, safe negative paths and no recovery authority for temporary, restricted or child launches. Count positive native runs separately from protocol fixtures and blocked routes.

## Release evidence

- [ ] 3.1 Verify cross-adapter behavior and synchronize delivered contracts.
  - Dependencies: 2.1, 2.2, 2.4, 2.5, 2.6, 2.7
  - Acceptance: Publish a per-version matrix for [A–E](specs/continuation.md#acceptance-scenarios), including a fresh return via a different backend and a subsequent same-agent restart for each admitted destination, restart after callback and compaction, negative tests and measured reasons for fresh/held outcomes. Exclude unverified profiles from supported claims. Run relevant scoped checks, architecture checks, formatting and Clippy as described in [verification](implement.md#verification-and-documentation-impact). Synchronize each delivered contract at its landing, then check the aggregate documentation and outstanding blockers.

## Verification

- Independent 6.1 review reproduced Claude and OMP cold reuse with installed CLIs and isolated loopback providers, Cursor fixture reuse, and Antigravity refusal when inactivity was unknown. The full Cursor trust suite timed out on review; scoped cold and trust-refusal checks passed. Storage and switching fixtures passed, but none of these four routes has an installed-CLI proof for sealed A → admitted B → fresh A → cold reuse of the new A. Per-adapter end-to-end checks of temporary, restricted and child contexts remain open.
- 6.1 remains open. The shared parent test covers changed memory, tool mode, revoked proof and a verified restore with no application reference. The resolved model and effort are checked again at commit, including when the submission requested the native default.
- Claude Code 2.1.185: installed CLI with a synthetic loopback provider, default then explicit model, three submissions across two service restarts. One native UUID, distinct new request IDs, previous exchanges once, no handoff. Deleting the e conversation left Claude's file unchanged. No paid inference or authenticated account qualification. This supersedes the earlier persistence opt-out decision for ordinary saved parents only.
- OMP 19.9.2: installed CLI, isolated loopback text only. Both IPC clients retained the native ID across two service restarts, with no repeated input. Missing or replaced journals required fresh handoff; lock contention and missing exit evidence held. No hosted account qualification.
- Cursor: `cursor_native -- --native-reuse` verified exact-ID private replay, new MCP authority, one fresh fallback after truncation and no input on an unexpected reverse request. The private archive is scoped to the e conversation. Both installed CLI attempts were rejected by the account plan; no successful real inference.
- Antigravity 1.5.26: two signed-in direct ACP turns demonstrated recall with the same ID and only new input on load. Concurrent clients could load the same ID without independent activity evidence. The subsequent best-effort service path now promotes a settled text head and checks private replay on load. The shared fixture exercises missing idle status, missing identity, changed replay, unowned traffic, explicit busy state and a refused load. Independent review found that cancelling a permission request during load could still allow a new prompt. The regression reproduced before the fix and now confirms cancellation without a prompt even when historical text matches. Signed-in service provider counts and renewed MCP authority remain unverified.

### Same-agent recovery revision

- Verification: 5.1 `native_heads_follow_settled_coverage_and_cannot_cross_a_local_cut` reproduced the old fallback to an earlier binding after another admission, then passed with the new restriction. An activation notice alone preserves eligibility, an uncertain dispatch prevents selection across reopen, and a confirmed rejection restores eligibility. `antigravity_native -- shared` passed the saved identity without seal check and cold fresh behavior.
- Verification: 5.2 the [eight-turn runs](service-evidence.md) passed on Windows with installed Codex 0.178.0, DSH 0.2.2-rc.5 and Pi at isolated synthetic endpoints. Both runs verified same-agent cold identity, fresh identity and one e reference on each actual change, then resume of the new identity. `pi_shared -- compact-return` and both server history context tests passed. All 13 architecture tests, workspace formatting and Clippy passed (warnings remain). Not evidence of hosted account eligibility.

- Independent verification: the installed eight-turn sequences, Codex and DSH `missing`, DSH `truncated`, Pi `resume` and `compact-return`, both OMP IPC paths and the Antigravity shared fixture passed. DSH initially stalled on turn five before an observed worker launch, then passed two serial repeats. Cause not established. DSH `--native-continuation unknown` passed separately with `E_TEST_DSH_PYTHON` pointing to Python 3.14.6; no input was sent. The store test also passed after adding an interrupted admitted input with zero coverage across lease reopen. Real idle retirement, desktop selection-only interaction and interruption after admission across a live switch remain unverified; 5.2 is not fully accepted.

### Windows integration before the same-agent scope revision

- Verification: 4.1 passed all five [installed service commands](service-evidence.md), including both eight-turn sequences, one Pi session file, missing suffix only on turn seven and no replay on turn eight. Missing native files and a truncated DSH log each led to exactly one fresh handoff. This supersedes the earlier six-turn limitation below.
- Verification: 4.2 passed `omp_acp` via `omp-loopback.mjs` in both TUI and Desktop IPC modes with OMP 19.9.2. Stop during streaming and review kept the same live session; restart used a new session with one ordered reference. A separate stock ACP probe observed load replay and MCP renewal, but list included a running target. 2.7 remains blocked on quiescence and durable revision evidence.
- Verification: 4.3 passed `claude_native --real-claude-cold` (2.1.185, synthetic endpoint), Cursor `--cold-reopen` and Antigravity `continuation`, `shared`, `managed` (protocol fixtures). A held Antigravity restore no longer publishes late replay as live activity. No signed-in Cursor or Antigravity result. Claude 2.1.185 honored changed guidance but its pre-input controls did not prove the selected UUID or idle state. This does not supersede 2.1.354 observations.
- Verification: 1.2–1.3 scoped store and server regressions plus `pi_shared` cases `compact-return`, `resume`, `checkpoints`, `callback-batches`, `receipts`, `parity`, `controls` passed. Immediate shutdown after control completion now preserves the native checkpoint; a local cut excludes old proof on restart. Actual idle retirement and the full A–E matrix remain open.
- Verification: 2.1 Codex 0.178.0 `steering_reuse.mjs`, the steered projection negative test and `dispatch_native -- continuation-proof` passed. Nine turns crossed a page boundary; one consumed steer survived cold restart once with renewed MCP. Legacy null revisions, compaction, general tools and account-backed identity remain unqualified.
- Verification: 2.2 DSH 0.2.2-rc.5 `probe-dsh-acp.py --check-resume`, `dsh_acp --native-continuation`, `--replay-tools` and adapter continuation checks passed. Read output survived once without tool replay. Clone and checksum damage forced fresh; unknown and oversized logs held; cancellation revoked proof. No hosted identity qualification.
- Verification: workspace formatting, Clippy (warnings remain) and `cargo test --locked --offline -j 2 -p e-server --test architecture` passed after adding OMP to the existing ACP dependency and cycle checks. No hosted inference, account changes or retention approval.

### Prior evidence

The [planning probes](qualification.md) establish protocol capabilities, not service acceptance. Implementation evidence below is scoped to Windows with isolated state, local synthetic endpoints and no hosted inference. No signed-in acceptance or retention approval is implied.

- 1.1, 2.1, 2.2: The [installed CLI service checks](service-evidence.md) passed for the original six-turn `reuse` scenario and `missing` on both adapters, and `truncated` on DSH. This includes two service restarts, an intervening Pi exchange, renewed MCP authority, native IDs, provider records and durable transcript order. These results do not cover the extended Pi return path or the full A–E matrix.
- 1.2: `native_heads_follow_settled_coverage_and_cannot_cross_a_local_cut` and `shared_route_v11_survives_upgrade` passed. They cover identical prompts on distinct bindings, absent proof, unresolved delivery, stale/foreign publication, ordering, reopening after local compaction and an upgraded store without head evidence.
- 1.3: The service passed the Pi `resume`, `checkpoints`, `callback-batches`, `receipts` and `parity` scenarios before the new effective-trust checks. The parity fixture now verifies a retired controller binding cannot cancel a child, while the replacement can consume the previously unsent result exactly once. It retains the recorded producer binding and epoch.
- 2.1: `dispatch_native -- continuation-proof` passed for successful, superseded, timed-out and late replies and shutdown. `workspace_scope_tracks_git_dir_not_head` passed. A verified turn can catch up over bounded superseded reads, not over missing admission or failed verification. The installed CLI returned cold thread metadata for an indexed session after removing its rollout; only the subsequent paginated read rejected the missing file. The service now distinguishes this case from a generic rejection.
- 2.2: The [DSH probe](../../../../../tools/probe-dsh-acp.py) with `--check-resume` passed on 0.2.2-rc.5. Across actual process exit, the stock ACP profile rejected the wrong cwd, listed the inactive exact session, appended only a session/end-seed marker on resume, retained the synthetic read exchange once, confirmed the requested model and disabled thinking, and replaced the old HTTP MCP tool inventory. This is a direct ACP check, not a service test.
- 2.3–2.6: [Qualification results and blockers](qualification.md). The installed 2.1.354 Claude probe reproduced both the missing pre-input identity and the old effective guidance after a changed launch. Keep native persistence off. Cursor and Antigravity lack signed-in storage or idle guarantees.
