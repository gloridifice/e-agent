# Codex Full access: offline Windows follow-up

Base `27da6878`; policy `cb8fa056`, callbacks `aff7407e`, service and installed probes `c4e57241`. Windows x64, Codex CLI/app-server 0.178.0, Node 24.21.0. These are disposable local checks, **not** a third hosted attempt. No account, login, installation, global configuration edit or replacement of earlier evidence. Tasks 3.4 and 4.1 remain blocked.

## Reviewer-only Windows reproduction

Follow-up to `486f040e`: adapter and negative controls `c1e045fe`, installed regression `05b277c3`. The earlier empty-home check below missed an explicit setting. This follow-up used temporary Windows profile, AppData, Codex home, workspace, service config and state directories, an allowlisted environment and the unauthenticated loopback provider. No real account, user configuration, external inference or additional hosted run was used.

```toml
approvals_reviewer = "user"
[windows]
sandbox = "unelevated"
```

With just these settings, official 0.178.0 `config/read` returned `approvals_reviewer: "user"` and an exact origin with `name.type: "user"`, a file, `profile: null` and a version. `windows.sandbox` had its own origin. Both `sandbox_mode` and `approval_policy` were null with no origins. `configRequirements/read` returned `requirements: null`. The experimental generated `ConfigLayerSource` distinguishes the base user file from a selected profile and managed sources.

- **Before:** The policy regression failed on Full eligibility. Through e IPC, `SetSessionPermission(Full)` reached the adapter, but the reviewer triggered `limit=native-profile`. Codex confirmed `read-only/on-request/user`; the first turn inherited that profile. PowerShell returned `CreateProcessAsUserW failed: 5` and did not create `write.txt`.
- **After:** The same `policy` probe confirmed `limit=none` and `danger-full-access/never/user`. Native rollout contexts on one binding matched the four levels in the table below. The two ordinary PowerShell calls exited 0, printed `probe-ok` and wrote the expected contents to `write.txt` and `again.txt`. Manual and Automatic stayed read-only. A missing, malformed, conflicting, managed or profiled reviewer origin does not qualify. Explicit limits, requirements, bounded execution, native confirmation and the live decision checks remain in force.
- **Limit:** In a separate control combining `windows.sandbox = "unelevated"` with explicit `read-only/on-request`, the escalated command, MCP and patch succeeded but the additional-permissions command hit error 5. The unchanged `policy-limited` fixture without that Windows override passed all six turns, including Manual denial. The repair prevents an unwarranted downgrade; it does not fix Windows process creation in an explicitly restricted sandbox or establish which settings were active in the hosted audit.

### Explicit escalation comparison (experiment only)

A disposable Cargo path override instrumented the adapter's command-review ingress and one-time reply encoding. The installed CLI, e IPC, loopback `exec_command` with `sandbox_permissions: "require_escalated"`, justification and PowerShell sentinel were the same in both runs. Only the Full thread and turn approval policy changed. No controller response was supplied.

| Confirmed profile | Command review received by e | Native result |
| --- | --- | --- |
| `danger-full-access/never/user` | None | Codex rejected escalation before execution: `approval policy is Never; reject command`. The success assertion failed and no file appeared. |
| `danger-full-access/on-request/user` | None; no e `accept` | Both Full calls exited 0 and produced the sentinel and files, including after Manual and Automatic. The rollout confirmed `on-request`. |

The same instrumentation detected `item/commandExecution/requestApproval` and a one-time `accept` for the standard `policy-limited` escalated command, and a non-accepting reply for Manual denial. Thus `on-request` allowed execution in the unrestricted probe **without** demonstrating broker approval. It is not a replacement for the contracted Full policy. The override was removed and the normal service rebuilt. No retry or policy switch shipped.

**Verification:** reran the commands below with the adapter library filter `policy::` (two passed), `dispatch_native`, `codex_native -- permissions` and `-- shared-children`. All passed. The three installed loopbacks, both Node syntax checks, `cargo fmt --all --check`, `git diff --check` and scoped adapter Clippy passed with the same six existing warnings. No change to tasks 3.4 or 4.1 or either audit verdict.

## Earlier selection, startup and execution

Direct app-server checks with experimental API enabled used an empty temporary `CODEX_HOME`, then a disposable Responses provider on `127.0.0.1`. In both cases `config/read` with cwd and `includeLayers:false` reported no non-null managed permission settings or matching origins. `configRequirements/read` returned `requirements:null`. The default `profiles` map is not an active `profile`. No default restriction or lost Full selection was reproduced. Do not ignore explicit settings or nonempty requirements on that basis.

The installed service probes start a separate `e-server` with global Manual, attach a new Codex conversation and use the same `SetSessionPermission` and `Submit` IPC actions as Desktop. They exercise the service actor, live policy snapshot, broker, SDK and installed worker, not GPUI clicks. The fixture rejects authenticated model requests and sends deterministic tool calls. In debug builds `EAGENT_CODEX_POLICY_TRACE=1` emits binding, effective level, restriction category, normalized requested thread profile, confirmation result and prepared turn settings to service stderr. No native config dump, command, prompt, arguments or workspace path. `inherit` means no override. Preparation is not a receipt. The Node driver independently checks all `turn_context` profiles in the disposable native rollout before cleanup.

| Case | Thread request and readback | Actual native turns, same binding within each case |
| --- | --- | --- |
| `policy` | Full, no limit, `danger-full-access/never/user`, confirmed | Full `danger-full-access/never/user`; Manual `read-only/on-request/user`; Automatic `read-only/on-request/auto_review`; Full `danger-full-access/never/user`. Both Full PowerShell calls returned the sentinel, exit 0 and correct workspace file contents. |
| `policy-limited` | Full, explicit native sandbox, `read-only/on-request/user`, confirmed | Six inherited `read-only/on-request/user` contexts. Full ran an escalated PowerShell command, prompted MCP tool, `apply_patch`, command with additional filesystem permissions, then a turn-scoped filesystem grant. The final Manual command reached the controller and a denial produced native rejection and no file. |

The limited fixture enables Codex's experimental permission tools only in its temporary config. It checks both command outputs and files, patch exit and file, the stdio MCP peer's returned sentinel, and the exact granted workspace with scope `turn`. No controller decision is supplied on a Full turn. Direct wire inspection confirmed `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval` and `mcpServer/elicitation/request` shapes, also checked against `codex app-server generate-ts --experimental`.

## Repairs and counterexamples

- A Manual launch with explicit `approval_policy = "never"` but no native execution limit used to disable callbacks for the binding lifetime. The SDK child peer failed after upgrading to a confirmed eligible Full turn. Eligibility now survives the startup level. A pinned non-interactive native restriction and explicit execution boundaries still prohibit escalation. `Ready.full_access` still reports startup evidence, not the broker's current authority.
- Installed MCP execution failed before the fix: the native form carries no `itemId`. It is now tied to exactly one outstanding MCP item by thread, turn, server, environment, tool and arguments. Only the native tool-approval marker with an empty form qualifies. The response is `accept` with empty content and no action metadata. The existing service broker issues and revokes the decision. No automatic answer to general questions or authentication.
- A real command with `network.enabled:false` plus filesystem write permission failed before repair; no file was created. Disabled network access no longer invalidates a valid overlay. Only the command gets `accept`; a supported separate grant echoes the qualified request with turn scope. Command network context and known stdin/human command kinds no longer require a proposed policy change or an explicit decision list. When present the list must offer exactly one `accept`. Replaying an explicit stdin `approvalId` with a different RPC ID produced `accept` before repair and `decline` after.
- The detached service peer checks 17 distinct replies for each of parent and ordinary child, including foreign environment, persistent root, missing/ambiguous/mismatched MCP owner, input-bearing form, missing turn and duplicate identities. The first combined fixture could enqueue nine negatives against an eight-entry refusal lane and intermittently retired the worker. Two groups with checked replies passed 10 consecutive runs. No capacity change or overload qualification. The shared-children scenario also covers pending upgrade, downgrade, controller transfer and child denial.

## Earlier reproduction and limits

Use `cargo test --locked --offline -j4` with each of `-p e-agent --test codex_native -- permissions`, `-p e-agent --test codex_native -- shared-children`, `-p e-adapter-codex --test dispatch_native` and `-p e-adapter-codex --lib permissions_require_native_evidence_and_respect_restrictions`. All passed. Use the printed test executables with `node crates/adapters/e-adapter-codex/tests/loopback.mjs` followed separately by `<codex_native.exe> policy`, `<codex_native.exe> policy-limited` and `<dispatch_native.exe>` (two turns and compaction); all passed. Workspace formatting, both Node syntax checks, `git diff --check` and scoped adapter Clippy passed. Clippy retained five existing `op_ref` warnings and one test-module ordering warning.

A direct native `require_escalated` request under `danger-full-access/never` was rejected **before** any reverse callback. The same native profile ran ordinary PowerShell successfully. With interactive `read-only/on-request`, a one-time `Get-ChildItem -Name` approval led to exit 0. E can answer an offered review, not reverse a pre-callback rejection or repair Windows process creation. The original empty-home checks did not reproduce `CreateProcessAsUserW failed: 5`; the reviewer-only follow-up above did. The earlier hosted profile, Windows token/job conditions and cause remain unknown. No policy retry, sandbox bypass or alternate execution path was introduced.
