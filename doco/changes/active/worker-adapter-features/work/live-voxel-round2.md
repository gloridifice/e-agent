# Voxel Desktop audit: second-round gate

The owner authorized one follow-up attempt on each of the six original routes after the repairs. Round 1 is closed: all six claims and all verdicts, captures and evidence stay in place. Neither an old plan nor a different round name can reopen a row. This preparation phase must send no hosted input. A separate formal phase runs the new plans and compares original screenshots from both rounds; fixture, setup and idle captures do not count.

## Prepare on Windows

Reuse the private pinned dependencies described in the [original preflight](live-voxel-preflight.md). From a clean checkout, rebuild the QA-only Desktop and its sibling service with `node tools/desktop-accept.mjs build`, then run `node tools/desktop-accept.mjs doctor`. Make the private `round2` directory once. Use fresh child paths for each preflight and its bound hosted outcome. Example (PowerShell):

```powershell
$qa = 'tools/desktop-voxel-accept.mjs'
$round = 'D:/MyProjects/Rust/e-agent-tui_worktrees/waf-live-audit/round2'
$five = '01-pi,02-codex,03-antigravity,04-dsh,05-claude'
node $qa preflight --round2 --only $five --out "$round/preflight-main" --hosted-out "$round/hosted-main"
node $qa preflight --round2 --only 06-cursor --cursor-fresh-trust --out "$round/preflight-cursor" --hosted-out "$round/hosted-cursor"
```

Both plans expire after 24 hours and identify the clean commit, staged pair, runner, exact batch and evidence files, existing six claims, CLI identities, dependencies, unchanged prompt, and their own hosted destination. The 01–05 batch uses only detached discovery and idle metadata; no model input. The Cursor probe opens one different, disposable, untrusted folder and requires refusal and cleanup. A future formal workspace is neither created nor opened by preflight. The resulting Cursor state is `awaiting-product-trust-and-native-mcp`, not a successful MCP exposure test.

In the separately authorized formal phase, pass each fresh plan and its own digest to `run --round2 --plan FILE --live DIGEST --only EXACT_BATCH --out BOUND_HOSTED_DIR`. Keep the batches serial, 01–05 then 06. Each row allows a single application send under Full access, on its pinned route, with at most 20 minutes per row and no alternative model, manual decisions or retries. Blocked rows do not send. Only the product may retry the correlated Cursor trust refusal in its new explicitly selected folder. Both phases honor the existing shared `hosted-claims/active-run` and `hosted-claims/cleanup-unconfirmed`; the single second-round claim per row is reserved before launch under `hosted-claims/round2/`. A failed or interrupted attempt is not reclaimed. Do not delete a claim, cleanup hold or previous output to run again.

Keep the [original single prompt and verdict rules](live-voxel-plan.md#single-prompt-and-verdict). Verify the native startup and broker evidence without treating app policy or a listing as proof of effective tool execution. A failure after settlement must still retain the final Markdown pixels and the failure facts. `rehearse --failed-tool --out NEW_DIR` exercises this on isolated loopback Pi with a deliberately missing file and an expected nonzero audit result. The official Playwright MCP setup and its scoped loopback tests do not establish model-side use, gameplay or native policy.
