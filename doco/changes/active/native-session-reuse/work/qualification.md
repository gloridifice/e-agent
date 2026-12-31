# Claude Code, Cursor and Antigravity qualification

Windows; disposable application state and workspaces only. No personal credentials, account data, trusted projects, trust/login changes or hosted inference. The Claude probe enabled retention only for its own synthetic session in a temporary home. Native probe results and offline service peer checks are reported separately.

## Task 2.3 — Claude Code 2.1.354

Ran the installed CLI directly with `tools/probe-claude-continuation.py`: isolated home/config, no tools, empty workspaces and a loopback Anthropic Messages endpoint. The SDK `initialize` was the only input on the pre-input runs; none issued a Messages request.

- With `--no-session-persistence` the synthetic turn returned the created UUID, but no transcript named for it existed and a later exact resume exited 1 before successful SDK initialization. An unknown UUID beside a real synthetic transcript and the exact UUID after deleting its transcript both exited 1 with the missing-conversation diagnostic. No silent fallback was observed in those controls.
- With retention inside the disposable profile, exact same-workspace `--resume <uuid>` accepted initialization and reported `idle`, without returning the target UUID in the pre-input frames. Launching from a **different empty cwd** against the still-existing UUID also accepted initialization and reported `idle` without a target UUID. No prompt was sent in that control; it does not say which workspace a later turn would use. An idle response, even on a process started with the requested UUID, is not positive workspace/owner/branch or independent whole-session idle evidence.
- On the exact same-workspace resume, the result identified the saved UUID only **after** input. The loopback provider received the old prompt, old reply and new prompt once each (`1,1,1`); the new invocation sent only the new prompt. The effective system prompt contained the **old** guidance once and the changed guidance zero times, despite the new SDK initialization supplying it. That retained-prompt mismatch is a negative result for compatibility, not successful qualification. The native transcript included attachment, API-request/shape/blob/route and user/assistant records even in this small tool-free scenario. No native tool, attachment payload, interrupted run, app MCP re-registration or command correlation was qualified by this probe.

**Blocked:** maintainer approval of a concrete opt-in, storage scope, access/visibility, retention, disable and deletion policy is outstanding. Native files can outlive e history. Keep persistence off; do not enable it or add implicit external deletion. Above the retention gate, a future candidate still needs independent pre-input verification of exact project/UUID and settled branch (including owned input and command/result correlation), effective prompt compatibility, and live tool scope. These observations are for 2.1.354 only and apply to none of the other supported fresh profiles by inference.

## Tasks 2.4–2.6 — negative service lanes and remaining gaps

| Profile | Existing owner / negative acceptance | Not qualified |
| --- | --- | --- |
| Claude Code | `claude_native` / `owned_turns` and its stream-json peer: service restart and Claude → Antigravity → Claude; passively page the e transcript without a launch, use three distinct native UUIDs with `--no-session-persistence`, and verify only one handoff block with the old exchange and (on return) intervening answer. Count actual stdin inputs; a new display binding alone cannot prove a fresh native launch. Existing loopback service coverage checks live review, interruption and no-auth refusal. | No approved retention, no authoritative pre-input workspace/identity from SDK initialization, changed guidance not honored by this resume, no complete A–E for a persistent service profile. Keep fresh. |
| Cursor 2026.12.15-99da7c2 | `cursor_native` / `complete_conversation` now uses an ordinary conversation through actual service exit and restart. The peer advertises load, but only a successful `session/new` may receive input; receipt must contain the old exchange once as e-provided reference. Check both preference snapshots against the original fixture, exact workspace, no process on reopen, and the synthetic trust refusal/fenced return from Codex. The auth-refusal peer asserts exactly `initialize` → `session/new` and no retry, login or prompt. Existing MCP tests cover ignoring an unlisted endpoint, not renewed tool authority on a load. | Planning advertised load/list, not verified retained cross-profile history. Signed-in native storage ownership outside or across separate `CURSOR_CONFIG_DIR`s, complete ordered replay/effective context, independent idle, native trust refusal and new tool listing on load are all unverified. The credential-free and signed-in native modes were not run in this lane. Keep fresh. |
| Antigravity 1.6.5 | `antigravity_native` / `continuation_and_absence`: exact-ID `session/list` → `session/load` → `session/list` against a protocol peer, wrong cwd stops after list, another session's chunk does not enter replay, and the text snapshot remains truncated. Even after `Ready`, a held load must refuse input with `Recovery` and write no native prompt. `shared::daemon_follow_up` distinguishes foreground completion from unresolved daemon work and checks an ordinary cold e reopen sends once via `session/new` with saved reference text, not load or resume. `shared::sharing` exercises a held unresolved tool and no bridge for non-personal auth; the `managed` peer models personal OAuth and MCP registration. | Planning advertised load/list/resume, not a whole-session idle fence. No authorized personal-OAuth native run; no proof of complete replay, active branch, quiescent restored work (including daemons and pending reviews), or current bridge scope after load. Preserve the hold on direct native loads and fresh shared activation. |

A–B: fresh fallback/hand-off and held load checks do not count as A–B reuse. C–E: wrong/missing IDs, wrong workspace, changed guidance, opt-out, synthetic refusals and unresolved work are negative controls only, not exhaustive pressure, tool, or privacy qualification. No profile in this report is admitted for shared native continuation. Do not use a different profile, automatic trust, login or a model probe to bypass the missing evidence.

## Reproduction and validation

Run the probe with the installed native 2.1.354 executable, not a shell launcher. Executed on Windows; printed all four pre-input cases plus the deleted case and checked the loopback message counts. It does not start `e-server`.

```powershell
python tools/probe-claude-continuation.py <absolute-path-to-claude-2.1.354.exe>
```

Ran these offline peer checks serially on Windows:

```text
cargo test --locked --offline -j2 -p e-agent --no-default-features --test claude_native
cargo test --locked --offline -j2 -p e-agent --no-default-features --test cursor_native
cargo test --locked --offline -j2 -p e-agent --no-default-features --test antigravity_native -- shared
cargo test --locked --offline -j2 -p e-agent --no-default-features --test antigravity_native -- dispatch
```

- Claude passed `prompt_refresh` and `owned_turns`, including local takeover during preparation of an unsent refresh, cold reopen, return handoff, and no duplicate native send. The test still requires the original submission frontend on refresh and the new frontend on its own subsequent send.
- Cursor passed cold reopen, two-way handoff, workspace-trust cancellation and fencing, and the synthetic authentication refusal.
- Antigravity `-- shared` passed. The direct `-- dispatch` fixture timed out waiting for a permission review on both unmodified baseline `05a1b53f` and the integration snapshot. The full target did not reach the held-load check. The direct timeout remains separate from shared session reuse.

The installed `--real-claude` service lane was not run. Do not run Antigravity `-- managed-live` without separate authorization. Peer checks do not grant real trust or prove native authentication, storage or idle behavior.
