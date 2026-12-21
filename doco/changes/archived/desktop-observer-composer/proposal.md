<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-19T15:14:23Z completed-at=2026-12-19T15:24:51Z archived-at=2026-12-21T07:26:34Z -->
# Replace the observer composer with a single takeover action

## Purpose
A connected Desktop observer sees a working editor and its tools under a separate read-only warning, even though the client cannot send. Make the available action clear without changing session authority.

## Scope and acceptance
For both local and remote observers, label the active conversation read-only in the dock header and replace the editor and tools with a centered ghost action. Keep the transcript and task rows available. Prevent hidden editing and duplicate requests. On failure allow retry; on confirmed takeover restore the draft and focus the active conversation. Losing control hides the draft without discarding it. Verify the native interaction and the shared control paths. Update Desktop presentation and session contracts. Do not change server policy, transport, disconnected recovery or the TUI.

## Result
Desktop observers now get a read-only header and a single ghost action. The editor, draft and attachments survive control changes. Pending requests suppress repeat clicks, and failures allow retry without clearing other warnings.

Verification: 14 scoped Desktop tests passed, including local IPC and loopback LAN takeover, failed retry, retained selection and keyboard ownership. Windows hidden fixtures at 1200×780 and 2200×1360 showed the observer bar. At 1200×780, hovering highlighted the action and clicking restored a focused editor that accepted text. No physical two-device or macOS run.
