# Live voxel audit runner handoff

No hosted prompt was sent during preparation. Keep the tracked change active. This setup does not certify an adapter, a subscription, a paid inference request or a rendered game.

## Runbook

Use the Windows interactive Desktop session from the repository root. Keep the audit root private and outside the checkout. PowerShell:

```powershell
$qa = 'tools/desktop-voxel-accept.mjs'
$audit = 'D:/MyProjects/Rust/e-agent-tui_worktrees/waf-live-audit'
node tools/desktop-accept.mjs build
node tools/desktop-accept.mjs doctor
node $qa setup --out "$audit/setup-NEW"
node $qa rehearse --out "$audit/loopback-NEW"
node $qa preflight --out "$audit/preflight-NEW"
# Separate hosted phase, with the digest printed by this exact preflight:
node $qa run --plan "$audit/preflight-NEW/plan.json" --live APPROVED_DIGEST --out "$audit/hosted-NEW"
# An expressly selected one-row run uses --only 03-antigravity (or --only 04-dsh).
```

Install `@playwright/mcp@0.0.86` and `three@0.180.0` with npm `--prefix "$audit/deps" --save-exact --ignore-scripts`, using `--offline` when cached. The machine setup used the cache for both packages. Set `PLAYWRIGHT_BROWSERS_PATH` for the install process to `$audit/deps/browser` and run the pinned `playwright/cli.js install chromium --only-shell` inside that dependency prefix. The actual setup used Chromium Headless Shell 159.0.8154.6, revision 1255. No global packages or profile changes are required. The runner checks the package and browser identities and binds them, the staged binaries, the driver, route evidence and fixed prompt to its digest. Changing the revision, binaries, driver or dependencies invalidates the handoff plan. The runner signs nothing on behalf of the user.

`setup` only uses the official browser MCP against its marked synthetic local page; the browser actually loaded the bundled Three.js module and created WebGL. `rehearse` uses installed Pi RPC with disposable credentials and an isolated loopback inference fixture; it opens the real hidden Desktop, clicks the Add project folder action, traverses project selection and both pickers, sends once and verifies native admission, settlement and process exit. It does not show model-facing Playwright. Keep setup/rehearsal artifacts outside the hosted directory. The folder chooser retains the normal Desktop workflow but supplies the single planned folder through the hidden platform's private picker result. The Desktop starts from a separate driver directory: the GPU stack may write an NVIDIA cache in process cwd, which must not pollute the fresh game workspace.

`preflight` performs fresh Desktop discovery and, where safe, an idle adapter session in a throwaway workspace with no conversation input. Success below means exact native route readback, official MCP initialize/list from the native adapter, and shutdown, not that the model used a tool. Cursor discovery is detached only; an idle probe never opens the final trust workspace. Playwright MCP logs only bounded protocol and tool metadata, correlated request/result IDs, console error counts and the designated screenshot bytes. Do not share raw captures blindly. This is directory and process isolation, not an OS sandbox for Full access; native profiles, permissions, policy, and provider charges still apply.

## Hosted evidence and stop conditions

The serial driver places one durable attempt claim per agent under `hosted-claims/` before launch. Do not delete a claim or a cleanup hold to retry. No model substitution, approval click, extra turn or unplanned application task is allowed. The separate service admission and worker-launch guards allow one planned send and native launch, with one additional Cursor launch only through the product's trust branch. The Desktop and service record transient decisions/errors independently of PNG sampling. The browser callback is native agent → registered Playwright MCP → official browser; the runner does not perform gameplay in a hosted row. `browser_run_code_unsafe`, browser evaluation and out-of-scope tool arguments are refused by the audit transport, not by editing the agent's permissions. PID verification covers the recorded Desktop, native process leaders and MCP server; tree ownership and shutdown are separately provided by the Windows job and browser process-tree teardown. A cleanup failure holds subsequent rows.

Review originals and the numbered contact sheet, especially native startup/route, transient events, the actual camera/voxel change across the three browser captures, the final Markdown, and any failure capture. A machine row ending in `needs-visual-review` is not an acceptance verdict. Omit missing frames rather than recreating them. Keep separate visual verdicts, preserve original failure evidence, and have the parent assemble the overview from actual hosted sheets only. `REPORT.md`, if present, came from the agent; the runner's `verdict.md` records the machine status separately.
