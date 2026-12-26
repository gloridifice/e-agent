<!-- doco:lifecycle v=1 created-at=2026-12-26T06:09:52Z completed-at=- archived-at=- -->
# workspace-bot-coordination

## Purpose
Allow an authorized project Bot to dispatch user-visible main sessions, observe results and continue work without occupying an inference request while waiting.

## Scope and acceptance
A genuine Bot run can select only enabled exact routes, start independent peer work, inspect status, append a prompt or request stop for an owned assignment, and process completion once. Keep responsibility across assignments. Resume the same project session on demand after local takeover, restart or confirmed failure when safe, and allow exact enabled route changes at idle. Preserve the assigned target even on first startup failure. Verify that ordinary and assigned Pi sessions can reopen large sealed histories without replaying old inputs. Guide only the Bot to coordinate, reuse owners and verify results. Explicit memory operations use the same store as Desktop. Keep existing worker approvals, local control and turn fencing. Ordinary launches retain their existing no-callback semantics. No general cross-session write access, managed child as substitute, remote Bot control or permanent inference loop.

## Result
Pending — not completed.
