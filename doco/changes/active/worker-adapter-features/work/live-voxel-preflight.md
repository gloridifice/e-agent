# Live voxel audit runner handoff

> Historical round 1 runbook. All six original claims are spent. Do not execute its old plans or commands; the authorized follow-up uses the [separate round 2 gate and runbook](live-voxel-round2.md).

No hosted prompt was sent during either preparation phase. The intervening Antigravity and DSH attempts both failed and exhausted their claims. Keep the tracked change active. This setup does not certify an adapter, a subscription, a paid inference request or a rendered game.

## Runbook

Use the Windows interactive Desktop session from the repository root. Keep the audit root private and outside the checkout. PowerShell:

```powershell
$qa = 'tools/desktop-voxel-accept.mjs'
$audit = 'D:/MyProjects/Rust/e-agent-tui_worktrees/waf-live-audit'
node tools/desktop-accept.mjs build
node tools/desktop-accept.mjs doctor
node $qa setup --out "$audit/setup-NEW"
node $qa rehearse --out "$audit/loopback-NEW"
$remaining = '01-pi,02-codex,05-claude,06-cursor'
node $qa preflight --only $remaining --out "$audit/preflight-NEW"
# Separate hosted phase, with the exact digest and only the authorized ready rows:
node $qa run --plan "$audit/preflight-NEW/plan.json" --live APPROVED_DIGEST --only READY_ROW_IDS --out "$audit/hosted-NEW"
```

Install `@playwright/mcp@0.0.86` and `three@0.180.0` with npm `--prefix "$audit/deps" --save-exact --ignore-scripts`, using `--offline` when cached. The machine setup used the cache for both packages. Set `PLAYWRIGHT_BROWSERS_PATH` for the install process to `$audit/deps/browser` and run the pinned `playwright/cli.js install chromium --only-shell` inside that dependency prefix. The actual setup used Chromium Headless Shell 159.0.8154.6, revision 1255. No global packages or profile changes are required. The runner checks the package and browser identities and binds them, the staged binaries, the driver, route evidence and fixed prompt to its digest. Changing the revision, binaries, driver or dependencies invalidates the handoff plan. The runner signs nothing on behalf of the user.

`setup` only uses the official browser MCP against its marked synthetic local page; the browser actually loaded the bundled Three.js module and created WebGL. `rehearse` uses installed Pi RPC with disposable credentials and an isolated loopback inference fixture; it opens the real hidden Desktop, clicks the Add project folder action, traverses project selection and both pickers, sends once and verifies native admission, settlement and process exit. It does not show model-facing Playwright. Keep setup/rehearsal artifacts outside the hosted directory. The folder chooser retains the normal Desktop workflow but supplies the single planned folder through the hidden platform's private picker result. The Desktop starts from a separate driver directory: the GPU stack may write an NVIDIA cache in process cwd, which must not pollute the fresh game workspace.

`preflight` performs fresh detached Desktop discovery and an idle adapter session, where safe, in a separate throwaway workspace. It sends no conversation input and never opens a final trust workspace. Readiness requires exact native route readback, official MCP initialize/list from the native adapter, and shutdown. Pi also confirms the application permission hook, and Claude checks both MCP servers after native helper registration. Cursor's disposable idle refusal is evidence of the trust challenge, not evidence of MCP exposure. A claimed row is never opened by idle preflight. The plan records only its selected rows, and `run --only` cannot add others.

For an explicitly authorized Cursor-only fresh-trust run, use a new private directory for each phase:

```powershell
node $qa preflight --only 06-cursor --cursor-fresh-trust --out "$audit/cursor-preflight-NEW"
node $qa run --plan "$audit/cursor-preflight-NEW/plan.json" --live APPROVED_NEW_DIGEST --only 06-cursor --out "$audit/cursor-hosted-NEW"
```

The version 3 plan scopes detached discovery to Cursor. It requires unambiguous native **Auto** → `cursor/default` without added effort, the pinned CLI package and acceptance build, successful official Playwright MCP/browser setup, and one untrusted launch and refusal in a separate empty directory that has been removed. It records `awaiting-product-trust-and-native-mcp`, not `ready` or a native tool list. The plan binds the probe artifacts and permits only one new Desktop workspace and send, with a 20-minute deadline and at most two native parent starts. Confirm the current plan and digest against this scope before using it. The product alone can authorize the second start. The live row must independently prove explicit folder selection and Full access, matching refusal and automatic retry, native model and prompt evidence, and the native Playwright handshake, listing, actual gameplay calls and rendering. Missing or failed evidence fails the hosted row; it cannot be repaired with the preflight setup screenshot.

Playwright MCP `0.0.86` deletes a Streamable HTTP session if an SSE heartbeat ping gets no reply. The default idle browser timeout in this build is one hour, and closing an idle browser does not delete the HTTP session. No-inference controls reproduced the 404 with an unanswered heartbeat, not with 166 seconds of ordinary inactivity. The audit sets the pinned server's `PLAYWRIGHT_MCP_PING_TIMEOUT_MS=0` in its child environment and uses the existing per-case hard teardown deadline. A no-inference soak through the real proxy retained the page and session after 166 seconds of silence. The old DSH proxy did not log GET/DELETE or whether the native client attempted a pong, so the historical trigger cannot be confirmed from its trace alone.

Playwright MCP logs only bounded protocol and tool metadata, correlated request/result IDs, console error counts and the designated screenshot bytes. Do not share raw captures blindly. This is directory and process isolation, not an OS sandbox for Full access; native profiles, permissions, policy, and provider charges still apply.

## Hosted evidence and stop conditions

The serial driver places one durable attempt claim per agent under `hosted-claims/` before launch. Do not delete a claim or a cleanup hold to retry. No model substitution, approval click, extra turn or unplanned application task is allowed. The separate service admission and worker-launch guards allow one planned send and native launch, with one additional Cursor launch only through the product's trust branch. The Desktop and service record transient decisions/errors independently of PNG sampling. The browser callback is native agent → registered Playwright MCP → official browser; the runner does not perform gameplay in a hosted row. `browser_run_code_unsafe`, browser evaluation and out-of-scope tool arguments are refused by the audit transport, not by editing the agent's permissions. PID verification covers the recorded Desktop, native process leaders and MCP server; tree ownership and shutdown are separately provided by the Windows job and browser process-tree teardown. A cleanup failure holds subsequent rows.

Review originals and the numbered contact sheet, especially native startup/route, transient events, the actual camera/voxel change across the three browser captures, the final Markdown, and any failure capture. Once Desktop shows a settled answer, the runner captures it before evaluating tool and other post-turn checks. Failed checks still fail the row and retain the original captures, event failures and independent error reasons. A machine row ending in `needs-visual-review` is not an acceptance verdict. Omit missing frames rather than recreating them. Keep separate visual verdicts, preserve original failure evidence, and have the parent assemble the overview from actual hosted sheets only. `REPORT.md`, if present, came from the agent; the runner's `verdict.md` records the machine status separately.
