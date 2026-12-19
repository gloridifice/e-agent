<!-- doco:lifecycle v=1 created-at=2026-12-18T08:07:06Z completed-at=- archived-at=- -->
# Remote workspaces on the LAN

## Purpose

Use one desktop with several execution hosts without copying a remote conversation store or installing the host's agents on the viewing computer. Today the same-user session service owns live work, but the desktop still opens the local database, interprets paths, discovers agents and reads files beside that service. A disconnected subscription loses control immediately. Forwarding the local protocol would both leak authority and address the wrong filesystem.

## Scope and acceptance

- Introduce a headless multi-host client. Keep local IPC local. Identify workspaces and conversations within a stable host identity. Move execution catalog, resource and workspace decisions to the owning server. Preserve local TUI participation, offline CLI inspection and isolated desktop fixtures.
- Offer opt-in LAN discovery and manual addresses with QUIC, hybrid post-quantum key establishment, post-quantum device authentication, independent identity verification, password pairing, host consent and revocation. Support temporary and remembered devices, user-specified and generated passwords. Never downgrade or trust discovery for authentication.
- Require both desktops for a new connection. Keep established visitors and their bounded reconnect window alive without the host UI. Close the idle service after the last user and settled work. Multiple visitors can connect; never relay other hosts.
- Separate pairing, connecting, attaching a workspace and subscribing to a conversation. The Projects globe shows a count only for connected devices. Use side navigation for Connect, Share this PC and Devices, with workspace add/remove and disconnect. Restore workspace bookmarks, never offline history. Offline workspaces are grey and locked.
- A visitor initially observes even an unattended existing conversation, can take control explicitly and controls its own new conversation. Serialize handoff per conversation, retain control briefly on transport loss and return it to a local subscriber on release or timeout. No stale mutations, duplicate sends, leaked drafts or implicit cancellation of accepted work.
- Serve history, live changes, queues, decisions, models, file completion, safe Preview and images from the execution host. Upload approved attachments only at send. Keep all remote content out of the client's durable state. Verify isolation with identical paths and IDs, host shutdown, reconnect races, resource pressure, tampered identity and unauthorized requests.

First release: Windows Desktop LAN, not WAN traversal, relays, remote PTY, remote administration, temporary workspace sharing or a remote CLI. Actual acceptance requires independent QA and a real two-device LAN exercise; loopback is not evidence of a physical network test.

## Result
Pending — not completed.
