<!-- doco:lifecycle v=1 created-at=2026-12-26T14:47:53Z completed-at=- archived-at=- -->
# Session activity stream

## Purpose
A conversation created by another client or a Workspace Bot can appear idle until opened. Catalog metadata discovers the conversation but does not describe the live work. Attaching every row would consume subscription capacity and could change control.

## Scope and acceptance
Publish bounded, read-only actor activity over same-user IPC and authorized LAN links. Desktop must show work, waits, background work, failure and elapsed time for unopened ordinary rows and matching Bot cards, including later manual work. Metadata discovery, subscription control, task ownership, drafts and unread evidence remain independent. No per-session polling, token feed, history loading, private visitor data or new persisted state. Recovery and mount retirement must fence stale updates. Upgrade clients and services together. Agent watches, Bot aggregate indicators and assignment policy are out of scope.

## Result
Implemented on the feature branch. See [verification and limits](work/tasks.md#verification). This change remains active for independent acceptance.
