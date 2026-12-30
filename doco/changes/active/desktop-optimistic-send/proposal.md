<!-- doco:lifecycle v=1 created-at=2026-12-30T02:22:38Z completed-at=- archived-at=- -->
# desktop-optimistic-send

## Purpose
Desktop leaves the submitted draft in place until acknowledgement and waits for scheduling before showing the message. On a slow link it is hard to tell whether Enter worked. See [#37](https://github.com/gloridifice/e-agent/issues/37).

## Scope and acceptance
Show ordinary outgoing messages immediately in local and remote chats. Clear the editor at local capture and let the user submit more messages while connecting a new chat or awaiting acknowledgement. Keep each route, delivery choice, citation and attachment with its original input. Show preparation until the existing progress or waiting row takes over, including inline Bot Steering. Never duplicate a bubble, replay its entrance or clear a newer draft, even for repeated text.

Keep failures visible and recoverable. Warn on uncertain delivery and never resend on reconnect. Preserve service scheduling, approval, reminder and history rules. No offline delivery, changes to slash commands, mobile, terminal or wire protocol.

## Result
Desktop now clears ordinary input at capture and shows the message or waiting row immediately. Each chat buffers up to four pending messages in memory, serializes writes after gaining control and replaces previews by submission ID. Rejected messages can be edited again. Lost replies warn without retrying or clearing a newer draft. Service scheduling, the wire protocol and persistent formats are unchanged.

All 34 focused Windows tests passed, including real local service and LAN cases. Hidden Desktop checks verified immediate feedback, rejection, editing and resubmission. Formatting, Clippy and the Desktop build passed.
