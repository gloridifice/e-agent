# Execution tasks

- [x] 1.1 Bind Bot capabilities and memory to real admitted runs
  - Design: [implementation](implement.md)
  - Acceptance: Authorized Bot calls use bounded state. Ordinary and remote callers gain no control.

- [x] 2.1 Dispatch and control authorized main sessions
  - Design: [implementation](implement.md)
  - Dependencies: 1.1
  - Acceptance: Assigned sessions have independent identities; disabled models and unrelated work cannot be controlled.

- [x] 3.1 Settle assignments and notify the coordinator
  - Design: [implementation](implement.md)
  - Dependencies: 2.1
  - Acceptance: Completion or failure wakes once without polling or unsafe replay.

- [x] 4.1 Verify delivery and synchronize current contracts
  - Design: [implementation](implement.md)
  - Dependencies: 3.1
  - Acceptance: Run scoped actor/bridge tests and an isolated real CLI or deterministic loopback workflow. Verify denial for ordinary/foreign callers, disabled routes, same-project restriction, visible independent launch, follow-up, stop, once-only result, restart and non-Bot regressions. Update runtime-and-adapters for the delivered mechanism.

- [x] 5.1 Order dispatch references and distinguish confirmed controller cancellation
  - Design: [implementation](implement.md)
  - Dependencies: 3.1
  - Acceptance: Verify repeated and queued follow-ups, live and paged restart positions, Bot-only guidance, stale dispatch rejection and once-only user cancellation callbacks distinct from Bot stops and normal completion.

- [x] 6.1 Resume owned sessions and select exact routes across phases
  - Design: [implementation](implement.md)
  - Acceptance: Verify idle local and cold continuation, context transfer, active user and stale control refusal, route changes and Bot-only management guidance.

- [x] 7.1 Continue confirmed failures and preserve ordinary Pi native resume
  - Design: [implementation](implement.md)
  - Acceptance: Keep the independent target through first startup failure, resume confirmed failures with only a new request, preserve human and uncertainty holds, and verify large sealed Pi histories and safe fallback through an isolated service.

- [ ] 8.1 Configure and inject scoped Bot guidance
  - Acceptance: Verify inherited and overridden behavior, reset, preview, rejected edits, persistence, service refresh and ordinary-session isolation. Synchronize delivered contracts.

- [x] 9.1 Support managed children of assigned main sessions
  - Acceptance: Verify explicit enabled routes, scoped management, callback settlement before Bot notification, and failure, stop, takeover and continuation boundaries without changing ordinary delegation.

- [x] 10.1 Separate passive viewing from intervention and recover eligible coordinator calls
  - Acceptance: Verify guarded local view transitions, real takeover and stop, late admission, same-turn reconnect, stale proof denial, lost response deduplication, redacted diagnostics, and the Desktop interaction path. Preserve existing model and route behavior.

- [x] 11.1 Take over and recover exact project sessions with user consent
  - Design: [implementation](implement.md)
  - Dependencies: 10.1
  - Acceptance: Verify local-only control transfer, user-created targets, uncertain assignment and binding recovery, separate enabled dispatch and scoped stop. Deny foreign, stale, unconfirmed and intervened requests. Preserve decisions, drafts, queues, live work, cancellation and cleanup holds. Synchronize current contracts. Run only against disposable state when a compile slot is assigned.

## Verification
- 11.1: `cargo test --locked -p e-agent --test codex_native -- workspace-bot-control` passed with an isolated service and synthetic Codex workers. The client created a session and kept control during manual work. After transfer, reclaiming control invalidated the handle. Startup reconciled an abandoned assignment with an uncertain delivery. Recovery retired the delivery fence without starting work or changing the original outcome. Both targets accepted separate briefs and scoped stops. `workspace-bot`, `workspace-bot-reconnect` and `workspace-bot-pi` also passed.
  - The scoped `e-server --features lan` tests (16), `e-agent-store --features host` Bot tests (16), Desktop GPUI, draft and IPC tests (9) and `cargo test --locked -p e-server --test architecture` (13) passed serially. The GPUI test reproduced a stale hold after clearing a restored draft before the first assignment, then passed with the fix. `cargo fmt --all --check` and scoped Clippy passed with existing warnings. No hosted model, real user session, native window or physical LAN pair was used. The fixture verifies the tool and permission checks, not a model’s interpretation of consent.
- 10.1: `cargo test --locked -p e-agent --test codex_native -- workspace-bot-reconnect` exercised a disposable service, the Codex MCP endpoint and the materialized Pi companion. Both coordinated before and after disconnect within one turn. An expired pre-admission edit never committed; a delayed admission released the held call. Discarding a launch response, reconnecting and submitting the same call ID produced one running task and no queued duplicate. Snapshot renewal, stale proof, observer presence, explicit takeover and redacted diagnostics passed. `workspace-bot` and `workspace-bot-pi` passed, including passive target open, follow-up promotion after detach, takeover withdrawal, stop and later manual work. Seven scoped server, five Desktop and one CLI tests passed. Desktop's IPC gap test checked rotated continuity and no replay. A separate hidden 2400×1600 Desktop fixture opened a running card and accepted a private draft without sending. These checks used synthetic workers, not a hosted model or a production workspace. Independent end-to-end acceptance remains separate.
- 9.1: The extended `codex_native -- workspace-bot` service fixture first reproduced empty delegation targets on the unopened peer. After the change it passed exact-route admission and refusals, same-call-ID sibling delegation from a callback, two consumed results before one final Bot response, failed review blocking a queued brief, child-only card cancellation, stale controls, manual work, a lost child without replay and restart. `workspace-bot-pi` passed using the materialized Node companion for delegation and receipt plus a Codex child. Both runs used disposable state and synthetic native workers. `callback-delegation`, `background` and seven focused `e-server --features lan` tests passed. `cargo fmt --all --check` and `cargo clippy --locked --workspace --all-targets --no-deps` passed with existing Clippy warnings. Hosted model behavior and Desktop acceptance were not exercised.
- The recovery pass covered 16 `e-server --features lan` tests, including unconfirmed cleanup, uncertain delivery, private recovery review, protected draft, stale controls and remote reservations. All 18 non-ignored Pi dispatch tests passed. The installed Pi seeded-side-run test also passed against its isolated loopback provider. Startup EOF has a stage-specific diagnostic; after dispatch, EOF still reports uncertain delivery.
- `cargo test --locked -p e-agent --test codex_native -- workspace-bot-pi` exercised the materialized companion and two synthetic Pi workers. A failed first launch received one new brief on the same target, a confirmed token-limit failure could not cause another result-driven attempt, and an explicit user turn continued that same review. The peer saw only the two new inputs. The same test binary passed `workspace-bot` including stale controls, model changes, receipt and user-cancellation regressions.
- Recovery regression: an ordinary Pi service fixture saved three 48 KiB user messages, then restarted on its sealed native file. Before the fix the next send failed with `Pi dispatch stream failed` before any new prompt. The repaired fixture reused the file, rejected an injected startup RPC failure without exposing the response body and accepted only the subsequent manual input. The isolated `pi_shared` checkpoint and queue regressions also passed.
- Offline Pi 1.10.0 startup with a disposable profile and synthetic JSONL, using both Node and the Windows command shim, returned six messages in a 148,745-byte `get_messages` response. A missing file returned the requested path but a new ID and zero messages. A corrupt file exited before RPC. No prompts, real profiles or accounts were used for this probe.
- `cargo test --locked -p e-agent --test codex_native -- workspace-bot` passed the extended disposable loopback. A new admitted turn after restart found the original owner by work/role. The cold peer received its earlier answer with the new input. An open local controller held off dispatch while drafting, queued a human turn during Bot work, and retained control for later phases. Stale controls and partial, disabled and in-flight route changes were refused. The same e ID handled a Codex model change, inherited route, effort change, Pi handoff and return to Codex with transferred context. Six new outcomes had receipts. A contradictory live confirmation left the final assignment uncertain without dispatch, callback or retry. All seven new accepted submissions had distinct card positions.
- `cargo test --locked -p e-agent --test codex_native -- workspace-bot-pi` passed with role lookup through the actual materialized companion. `shared-routes` passed the ordinary handoff and model-change regression suite. Both use synthetic workers, not live accounts.
- `cargo test --locked -p e-server --features lan --lib -- assignment_respects_remote stale_assignment_stop cold_observer_is_private_and_takeover bot_cannot_be_attached` passed four tests including active remote control, reconnect reservation, stale takeover, waiting human input and safe local continuation.
- `cargo test --locked -p e-server --features lan --lib -- stale_assignment_stop cold_observer_is_private_and_takeover bot_cannot_be_attached` passed 3 tests. The stale card left both waiting prompts intact; ordinary StopMain still interrupted and cleared them. The visitor received a redacted refusal and could not attach to the coordinator.
- `cargo test --locked -p e-agent --test codex_native -- workspace-bot` passed. The disposable Codex loopback covered a hidden Bot, memory edits, route and project checks, duplicate calls, launch, follow-up, cancellation, stale control refusal and recovery of abandoned assignments. Seven live dispatch sequences, including a queued follow-up, matched paginated history after service restart. The target rejected stale task, dispatch and controller identities and protected subsequent manual work. Six callbacks had separate receipts. Only the confirmed card and ordinary controller interruptions carried user cancellation, not the Bot stop, failure or normal completions (including completion racing an interrupt). The coordinator received the communication guidance; its ordinary peer did not.
- `cargo test --locked -p e-agent --test codex_native -- workspace-bot-pi` passed. Node executed the materialized Pi companion against the isolated service, with fixture Pi RPC workers for the Bot and its independent peer. Verified tool scope, exact route, result and memory write from the admitted wake-up. The same test binary passed `background` and `callback-delegation` for ordinary sessions.
- `cargo test -p e-server --features lan --lib -- bot_cannot_be_attached_even_with_a_live_workspace_mount session_observation_transport_permissions_and_live_status mcp_history_waits_only_for_its_dispatched_prompt delegation_and_background_switches_do_not_remove_unrelated_guidance` passed (4 tests).
- Scoped rustfmt, `node --check` on the Pi companion and `git diff --check` passed. `cargo clippy -p e-server --lib --features lan,acceptance` passed with existing warnings. The session callback contract now documents Bot-specific permissions and delivery.
- `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets --no-deps --message-format short` (existing warnings), `git diff --check` and `cargo build --locked -p e-agent -p e-desktop --bins` passed. CLI, Desktop and service were built together for local IPC 62 in the isolated bot-next Debug output.
- Formal Desktop acceptance remains with integration. No live model or personal state was used. Retired or locally controlled peers require a new authorized follow-up at safe idle; uncertainty never authorizes replay. Keep this change active.
