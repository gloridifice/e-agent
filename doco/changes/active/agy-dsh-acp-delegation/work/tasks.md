# Execution tasks

- [x] 1.1 Isolate reusable ACP transport primitives without changing agy behavior.
  - Acceptance: Existing agy handshake, permission, disconnect and pending-work fixtures pass. Provider policy remains outside the shared transport.
- [x] 2.1 Implement direct DSH ACP worker and shared-session activation.
  - Dependencies: 1.1
  - Acceptance: Through e-server, two consecutive prompts settle separately, a blocked native child delays natural success, foreground cancellation is confirmed by the matching prompt reply, and process death cannot report completion or replay the input. After cancellation, isolate the old binding with no reuse, dispatch, result delivery, replay or retry; verify teardown of the old session and its descendants before fresh activation. Preserve native approval decisions.
  - Blocked: none
- [ ] 2.2 Qualify managed parent and child roles on both backends.
  - Dependencies: 2.1
  - Acceptance: Each backend both calls the managed tool and executes a child. Verify normal result, duplicate admission, cancellation, unresolved child work, frontend detach/reattach and binding replacement. Confirm only the original binding can consume a result. Keep worktree ownership and one-time approval boundaries intact.
  - Blocked: The installed DSH CLI passed with a loopback model, but this environment has no configured authorized live DeepSeek Messages endpoint and credential for the live qualification. Do not treat the loopback model as live qualification.
- [ ] 3.1 Switch the product route and retire the DSH bridge integration.
  - Dependencies: 2.2
  - Acceptance: A clean install needs only the DSH CLI for this route. An incompatible or absent CLI yields an actionable error, never fallback. No legacy migration, profile deletion, bridge setup requirement or stale release hook. Align overlapping shared-session planning with the cutover.
- [ ] 3.2 Verify the release path and synchronize current contracts.
  - Dependencies: 3.1
  - Acceptance: Run isolated native checks and scoped agy/DSH, Pi/Codex delegation regressions; verify packaging, workspace formatting and Clippy. Record versions, observed outcomes and any deferrals. Retire obsolete bridge specifications and deployment instructions; distinguish delivered guarantees from probes.

## Verification
- 2.2 Antigravity default activation (Windows): `cargo test -p e-agent --test antigravity_native` passed without an opt-in flag. Fixtures covered personal OAuth parent/child delegation and ordinary conversation without managed tools or delegation guidance when only another authentication method was advertised. The live check below was not repeated for this change.
- 1.1 (Windows): `cargo test -p e-agent --test antigravity_native` passed. The process fixture exercises ACP handshake, one-time decisions and withdrawal, frontend detach/rejoin, pending work after `end_turn`, and now actual native stdout loss after admission without confirmed settlement. The existing experimental managed agy fixture also ran; it is not live qualification. `cargo test -p e-server --test architecture -- server_production_modules_are_acyclic_and_isolated` passed, including the new provider-neutral transport boundary.
- 2.1 preflight (Windows, DSH 0.2.2-rc.5, Node 25.8.0): the isolated base probe passed after an initial initialize timeout. The added descendant-cancellation check reproduced the mismatch; neither probe uses e-server. No DSH ACP product route, release acceptance, or authorized live parent/child qualification was run. Tasks 2.2, 3.1 and 3.2 remain pending behind 2.1.
- 2.1 (Windows, DSH 0.2.2-rc.5, Node 25.8.0):
  - Windows Job Object teardown fence: `E_TEST_DSH_LAUNCHER="$(npm root -g)\@deepseek-ai\dsh\lib\bin.js" cargo test -p e-server --lib dsh_cancellation_empties_job_with_live_stdio_mcp_helper -- --ignored --nocapture` passed (`ActiveProcesses 9 -> 0`, both launcher and stdio MCP helper handles signalled).
  - Deterministic e-server fixture: `cargo test -p e-server --test dsh_acp` passed (consecutive prompts, process death unconfirmed, unowned cancel/poison path, incompatible launcher error).
  - Installed DSH 0.2.2-rc.5 through e-server (loopback model fixture): `E_TEST_DSH_LAUNCHER="$(npm root -g)\@deepseek-ai\dsh\lib\bin.js" cargo test -p e-server --test dsh_acp -- --native` passed (consecutive prompts, native child hold, Deny once, matched cancellation, verified Job Object teardown and fresh binding).
  - Regressions: `cargo test -p e-agent --test antigravity_native --test dsh_shared`, `cargo test -p e-server --test architecture -- server_production_modules_are_acyclic_and_isolated`, `cargo fmt --all --check`, and `git diff --check` all passed.
  - Limitations: Unix/Linux process-tree fence is not qualified on this host; live model / MCP delegation roles remain for 2.2, cutover for 3.1, and release verification for 3.2.

- 2.2 (Windows): `E_TEST_AGY_EXECUTABLE=<absolute agy path> cargo test -p e-agent --test antigravity_native -- managed-live` passed with agy 1.5.22 and native personal OAuth: real parent and child, one scoped native MCP approval if requested, expected child answer, and consumed result in the ledger. The test uses a temporary `e-server` state root and separate temporary agy workspaces.
- 2.2 (Windows): `cargo test -p e-server --test dsh_acp -- --native` passed with `E_TEST_DSH_LAUNCHER` pointing to the installed DSH 0.2.2-rc.5 launcher and an isolated loopback Messages fixture. The test exercised actual HTTP MCP discovery and invocation, a fresh DSH child without the binding's managed endpoint, a single consumed result, and a completed result retired as `Unreconciled` when its parent was cancelled before delivery. Supplies neither live DeepSeek inference nor non-Windows qualification.
- 2.2 live DSH check: run `cargo test -p e-server --test dsh_acp -- --managed-live` on Windows with DSH on PATH, an authorized HTTPS Messages base in `DEEPSEEK_BASE_URL` and its credential in `DEEPSEEK_API_KEY`. The test isolates the DSH home, uses a text-only brief and does not need a global login or profile change. Not run here. 3.1 and 3.2 have not started.
- Final workspace verification is not complete: concurrent side-branch work changed the runtime command and storage signatures between runs. Rerun the scoped suites, workspace formatting and Clippy once that work builds. No change was made to the concurrent implementation to force these checks through.
- `doco context agy-dsh-acp-delegation` refused a pre-existing hard-linked release executable in the build directory; the selected change, current contracts and overlapping plans were read directly. Scoped `rustfmt --check` and `git diff --check` passed. `doco check agy-dsh-acp-delegation` passed its mechanical checks with unfinished-task and blocker warnings.
