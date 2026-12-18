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

## Remaining independent checks

The recheck of `18d9125` stopped after building the hidden live desktop probe. It produced partial logs and fixture screenshots, not a final verdict. The two DSH scenarios below reproduced defects on that revision; their successful probe exits meant the defects were observed. Run the corrected expectations against `bb7d93f` or its successor. The checked tasks above describe implementation, not independent sign-off.

- [ ] 3.1 Recheck DSH turn and nested-call ownership over the deployed WebSocket bridge, not just ACP.
  Dependencies: 2.2
  Acceptance: After `turn/end` and idle, a late call must be refused without a dialog even if settlement is still unknown. A new turn without fresh admission must not reopen reviews. A complete `tool/code-dispatch-start` under the matching live `run_code` parent and root must offer one manual decision. Reject a missing parent, mismatched root, completed subcall or retired ancestor. Check that abort withdraws the right request without answering its successor.
- [ ] 3.2 Finish the connected desktop and terminal checks against the same isolated service.
  Dependencies: 2.2
  Acceptance: Use distinct client and server config roots. Both clients must show the service value on reopening settings and reflect acknowledged edits; an observer cannot change it. Check a long child review at both ends of the scroll range, including the task, action, scope and controls. Verify that takeover, withdrawal and disconnect cannot replay a decision or apply a stale click to the next request. Keep the hidden-window captures and a chronological overview.
- [ ] 3.3 Obtain a final independent verdict on the candidate before merging.
  Dependencies: 3.1, 3.2
  Acceptance: Confirm the original five findings and both DSH follow-ups against the same candidate. Include Codex native rule enforcement, direct bridge refusal, one-time local allow and deny, invalid settings, unknown environments, constrained children and non-tool decisions. Check duplicate answered request IDs on Cursor and DSH ACP for a second response. Record the revision, evidence, remaining failures and the distinction between real CLI runs and simulated peers. Keep this change active until the independent reviewer reports a pass.

## Verification

Recheck on Windows after the independent review:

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
