# Execution tasks

- [x] 1.1 Implement controller-fenced preference and server policy.
  Acceptance: Missing preference defaults on; invalid config cannot enable access; edits preserve unrelated settings.
- [x] 1.2 Apply to native workers and managed children.
  Dependencies: 1.1
  Acceptance: Confirm launch policy, gate commands, serialize concurrent reviews and distinguish refusals. Keep non-tool decisions explicit.
- [x] 1.3 Expose settings and reliable decision delivery on both clients.
  Dependencies: 1.1
  Acceptance: Manual decisions remain visible, identity-bound and recoverable without automatic retry.
- [x] 2.1 Update current contracts and run development checks.
  Dependencies: 1.2, 1.3
  Acceptance: Record scoped tests, hidden fixture, formatting, Clippy and Doco results and gaps.

- [x] 2.2 Resolve the independent review findings on native rules, manual approvals, service authority, WebSocket decisions and pinned identity.
  Dependencies: 2.1
  Acceptance: Preserve native execution policy, present confirmed local Codex reviews, show the serving process's setting across config roots, relay one-time DSH decisions and keep the child and scope visible through scrolling.

## Independent checks

- [x] 3.1 Recheck DSH turn and nested-call ownership over the deployed WebSocket bridge, not just ACP.
  Dependencies: 2.2
  Acceptance: After the “turn/end” event and idle, a late call must be refused without a dialog even if settlement is still unknown. A new turn without fresh admission must not reopen reviews. A complete “tool/code-dispatch-start” event under the matching live `run_code` parent and root must offer one manual decision. Reject a missing parent, mismatched root, completed subcall or retired ancestor. Check that abort withdraws the right request without answering its successor.
- [x] 3.2 Finish the connected desktop and terminal checks against the same isolated service.
  Dependencies: 2.2
  Acceptance: Use distinct client and server config roots. Both clients must show the service value on reopening settings and reflect acknowledged edits; an observer cannot change it. Check a long child review at both ends of the scroll range, including the task, action, scope and controls. Verify that takeover, withdrawal and disconnect cannot replay a decision or apply a stale click to the next request. Keep the hidden-window captures and a chronological overview.
- [ ] 3.3 Obtain the owner's independent verdict on the merged local master revision.
  Dependencies: 3.1, 3.2
  Acceptance: Confirm the original five findings and both DSH follow-ups against the same candidate. Include Codex native rule enforcement, direct bridge refusal, one-time local allow and deny, invalid settings, unknown environments, constrained children and non-tool decisions. Check duplicate answered request IDs on Cursor and DSH ACP for a second response. Record the revision, evidence, remaining failures and the distinction between real CLI runs and simulated peers. Keep this change active until the independent reviewer reports a pass.

## Verification

Windows recheck of `95b8d69` and the local ACP correction (Git blobs `4aaa1a9` for Cursor and `1210d6f` for DSH):

- 3.1 passed before and after the ACP correction. Ran `e dsh setup` in a disposable DSH home with 0.1.1-rc.2. The deployed-copy upgrade gate, 115 bridge tests and protocol and asset checks passed. A simulated host drove the deployed plugin over loopback WebSocket to the real service and PTY. With automatic approval on, the first nested request was aborted and the second waited for an explicit one-time allow. A separate manual denial reached the host. Orphan, wrong-root, finished subcall, retired ancestor, post-end idle and unadmitted next-turn requests were refused without input. No whole-turn settlement was advertised.
- 3.2 passed with a real PTY and the live Desktop driver on one isolated service. A disposable build connected the hidden renderer to that service instead of a fixture. The production hidden launcher remains fixture-only. With the client file set to On, both clients read Off. The desktop observer could not toggle it. Terminal confirmation changed the service to On, Desktop showed On on reopening and changed it back after takeover. The terminal regained control and read Off. Only the server file changed.
- A simulated Codex parent and managed child supplied a 140-line patch. At 1600×1040 both scroll limits showed the full task ID, file action, one-time scope and buttons; the tail remained readable at 1120×760. Withdrawal of request 101 sent no answer. Desktop denied 102, disconnected with 103 pending, and the terminal took control and allowed only 103. The peer saw exactly those two replies. The live driver test separately injected a stale click and a lost acknowledgment. Local artifacts (not tracked): target/accept/overview.jpg, numbered PNG and PTY captures in target/accept/captures, dual2.out and the peer trace in dual-QQiKpH/codex.log.
- 3.3 found a duplicate reply on both ACP adapters. A simulated peer requested one command, received the selected one-time denial, completed the tool and prompt, then repeated the same request ID before another prompt. Both adapters sent a second `cancelled` response on `95b8d69`. The correction retains permission IDs until the next prompt dispatch and checks them before the fallback refusal. Repeating the probe during the active turn and after settlement now yields one response and retires the faulty binding on each adapter. These are developer reruns of the correction, not independent sign-off.
- Real Codex CLI 0.178.0, temporary config, real PTY and loopback Responses endpoint: one-time allow produced the expected PowerShell marker, deny and an invalid setting followed by deny returned user rejection, and an explicit forbidden rule blocked execution with its rule-specific reason even with automatic approval on. No hosted inference.
- Scoped Cargo checks on the corrected sources passed: `codex_native`, `cursor_native`, `dsh_shared` (3), `dsh_acp`, service `permissions` (2) and desktop `live::tests` (8). The Codex peer covered direct background-tool refusal, unknown environment, constrained children and explicit questions. The native CLI and protocol simulations are separate evidence. The reviewer who reproduced the duplicate also changed the adapters. The owner requested a local merge first and will perform the final acceptance on master.

Earlier development recheck on Windows:

- Isolated Codex CLI 0.173.0 and 0.178.0 with a loopback Responses fixture and real PTY: local reviews displayed and denied. Also checked one-time approval, switching off a live binding, invalid settings and a native forbidden rule on 0.178.0. No alternative shell was registered or started. A split-root PTY showed the server's Off → On → Off across acknowledged edits.
- `cargo test --locked -p e-agent --test dsh_shared` (3), `bridge` `npm test` (115), protocol and release asset checks passed. `npm run verify-dsh-upgrade` passed on an isolated deployed copy with DSH 0.1.1-rc.2. A loopback WebSocket smoke also checked host abort, late response, deny and allow-once with a simulated host callback. No provider or running user service was used.
- Repeated the native adapter fixtures, shared frontend, service policy, eligibility, IPC and desktop driver checks. Hidden desktop fixture with a synthetic 140-line child patch and the production formatter and renderer kept the task, action, scope and controls visible at the tail at 2400×1600 and 1120×760. Workspace formatting, Clippy (warnings only) and diff checks passed. Independent re-acceptance pending.
- Follow-up: `dsh_shared` (3) and four isolated PTY scenarios against the deployed WebSocket bridge with a simulated host passed. Verified explicit approval of a live Code Mode subcall, refusal of orphans and finished descendants, and refusal after turn end even if another turn starts without admission. Formatting, scoped Clippy (warnings only) and Doco checks passed.

Development checks on Windows, with isolated config and state:

- Passed scoped Rust tests: server permissions (2), frontend config (2), TUI settings (14), desktop live driver (8) and desktop keyboard ownership (1). The driver test covers rejection, a fresh explicit answer and disconnect before acknowledgment.
- Passed local protocol fixtures: `codex_native`, `pi_shared`, `antigravity_native`, `cursor_native`, `claude_native` and `dsh_acp`. Codex covered detached main and child grants, refusal redaction, concurrent manual reviews, controller edits and the background-command boundary. Protocol fixtures are not provider certification.
- Passed the real PTY `settings` scenario and a separate on/off/on check against the temporary config. Used copies of the matching `e` and `e-server` binaries outside Cargo's profile directory because the isolated Windows environment could not resolve the development data directory there.
- Hidden desktop fixture: standard review remained open on Enter, Page Down and Escape. Separate Allow and Deny clicks dismissed it. General settings showed the enabled switch and disabled state after a click. This was a short fixture review, not a long native diff or a connected two-client visual test.
- Workspace formatting, Clippy across all workspace targets (warnings, no errors), diff whitespace and active Doco checks passed. No live provider runs or changes to user profiles. Independent acceptance remains pending.
