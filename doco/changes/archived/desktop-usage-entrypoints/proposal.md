<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-21T06:06:30Z completed-at=2026-12-21T06:20:27Z archived-at=2026-12-21T07:27:22Z -->
# desktop-usage-entrypoints

## Purpose
Make saved usage easier to find without scrolling to the sidebar footer or leaving the conversation composer.

## Scope and acceptance
- Put a History icon in the Projects heading between the existing Connect and Add project icons. Match their controls and keep Connect's availability unchanged. History opens the global usage overview. Remove the duplicate footer button, not the subscription meters, View action or conversation toolbar button.
- In a local desktop conversation, run /history without arguments from slash completion or by submitting the full command. Open that conversation's overview without sending or queuing a prompt. Do not make the command available to visitors or change terminal behavior.
- In the native Windows mock, click History, then use both composer paths and check the selected pages and conversation. Check that no submission occurs, and update the current [interaction contract](../../../specs/interaction-and-sessions.md#desktop-usage-statistics).

## Result
The Projects History icon opens global usage and replaces the footer shortcut. The local composer command opens the current conversation overview. The View and conversation toolbar actions remain available.

**Verification:** Built the native Windows Desktop with locked dependencies. In the hidden mock at 1500 × 1000, the sidebar icon opened the global overview and keyboard completion and direct command entry opened two different conversation overviews. Checked Chinese and English labels, the retained View and toolbar actions, and unchanged transcript regions with no queued or sent message. The Desktop completion suite also verified that a working conversation dispatches only its own statistics read. No live service, LAN visitor or terminal session was exercised for this change.
