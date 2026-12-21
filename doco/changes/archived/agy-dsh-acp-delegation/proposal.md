<!-- doco:lifecycle v=1 created-at=2026-12-11T04:46:13Z completed-at=2026-12-21T08:41:18Z archived-at=2026-12-21T08:41:39Z -->
# Antigravity and DSH delegation over ACP

## Purpose
Make Antigravity and DSH usable both as parents that delegate and as managed child workers. Replace the DSH WebSocket plugin with the DSH CLI's ACP profile: the plugin can confirm inbox admission, not completion of the corresponding task.

## Scope and acceptance
- `e --agent dsh` uses local ACP stdio only, qualified against DSH 0.2.2-rc.5. No bridge setup, fallback, dual route, legacy transcript compatibility or migration. Retirement of shipped integration assets does not authorize deletion of user data.
- Both backends can call `e_delegate` from an admitted parent run and return a managed child result to its owning conversation. Parent guidance prefers managed delegation without disabling native child tools. Worktrees remain optional and parent-owned.
- Consecutive inputs, cancellation and result delivery require evidence for the exact operation. Never infer descendant settlement from silence, a disconnect or a foreground return with unresolved work. Duplicate calls, reconnects and binding changes do not create duplicate tasks or redirect results.
- Keep existing native permission decisions, actor ownership and task storage. No new task scheduler, Pi/Codex transport rewrite or guarantee of crash recovery for a native process.

## Result
Delivered the DSH ACP cutover and managed delegation integration. Windows native and loopback checks passed, and a live Antigravity parent/child check passed. Hosted DSH inference and non-Windows qualification were not run; the owner accepted these limitations for archival.

## Verification
Recorded Windows ACP, cancellation, architecture and installed DSH loopback checks passed; loopback is not live DSH inference.
