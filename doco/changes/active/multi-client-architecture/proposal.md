<!-- doco:lifecycle v=1 created-at=2026-12-20T05:33:25Z completed-at=- archived-at=- -->
# Multi-client architecture

## Purpose
A visitor currently needs a local service even to connect to another computer. Desktop also owns conversation recovery and imports server storage types into its presentation interface. Adding mobile by copying those paths would duplicate delivery and authorization rules. Share client behavior without giving every frontend host authority.

## Scope and acceptance
- Separate portable session framing, outgoing links, client state and native presentation from local execution. Reorganize existing crates as needed. Keep the TUI independent of GPUI and migrate one shared conversation behavior before requiring wider adoption.
- Remove the desktop application's production dependency on the server library, including indirect dependencies. Use same-user IPC for live service operations and a narrow independent interface for authorized offline storage. Preserve existing desktop service identity ownership, local behavior, fixture isolation and offline operation.
- Build a remote-only iOS client, not a reduced protocol or a local server. First deliver a real LAN conversation with reconnect and authorized Preview. Track remaining desktop visitor capabilities explicitly, including attachments, images, session management and host-advertised model selection. Qualify Android separately before committing to its renderer.
- Prove desktop proxy and mobile direct access enforce the same host permissions, mount invalidation and unknown-delivery rules. Retain persisted data and LAN wire compatibility. The integrated local IPC v53 upgrade requires matching CLI, Desktop and service builds; reject mixed versions at negotiation. No silent migrations or security downgrades. Each stage must leave existing products releasable.
- No public Internet connectivity, relay deployment, new host grants, wholesale TUI rewrite or Android product release. The offline demo is reference material, not a production dependency.

## Result
Pending — not completed.
