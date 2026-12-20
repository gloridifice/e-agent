# Change target specification

## Scope and current contracts
This is a target, not current behavior. Preserve [LAN admission](../../../../../specs/runtime-and-adapters.md#lan-admission-and-control), [bookmarks](../../../../../specs/configuration-and-storage.md#execution-host-bookmarks), [remote workspaces](../../../../../specs/interaction-and-sessions.md#remote-workspaces) and [projection](../../../../../specs/presentation.md#shared-content). The exception to desktop service-owned visiting is a new, separately composed mobile visitor, never a desktop fallback.

## Requirements
A desktop visitor uses a service-owned link. A mobile visitor owns only its outbound link and private device identity, not sharing, host management, execution or host storage. Both receive only scoped workspace and subscription capabilities. Client state must not grant rights. The host remains authoritative for permissions, queue settlement, durable history and resource release. Local and remote resource identifiers are not interchangeable.

## Boundaries, errors and compatibility
The integrated catalog and ACP contract requires IPC v53. Reject v52 clients on v53 services and v53 clients on v52 services during the handshake, before any application request. Upgrade the local CLI, Desktop and service as a matching set. Keep existing LAN admission, consent, version, limits and recovery window. No automatic password retry, pin fallback, replay of uncertain operations or persistence of continuation credentials. On foreground, confirm live access or replace the link before resuming a valid subscription. Expired continuation requires fresh admission under existing trust rules, not automatic restoration of control. A missing resource stays unavailable. Local maintenance must retain exclusive-lease checks and never be used as fallback for failed online writes.

## Acceptance scenarios
1. **Composition:** build each consumer independently. Mobile cannot launch a service, manage a host or open its database. Desktop has no production server dependency and never dials directly. TUI has no native UI dependency. Fixtures do not open service or history.
2. **Visitor parity:** with a real host, enter the LAN address, pair with consent, mount, page the catalog, choose a model, observe, acquire control, send once, stream, stop and inspect authorized Preview. Repeat through the proxy and direct adapters. Reject canceled consent, identity changes and revoked access. Check role-based controls, permitted attachments, images, queue edits and one-time decisions against desktop visitor behavior.
3. **Recovery:** interrupt after a write but before acknowledgment. Resume both within and beyond the continuation window; check control, history and pending status without resending. Retire a mount during a resource request, then remount. Old completions must not update the new view. A projection gap triggers one local resync, not a send.
4. **Continuity:** open existing data with an isolated copy. Verify settings, bookmarks, drafts, layouts, hidden rows and history; active leases prevent destructive maintenance. Check desktop gallery, local chat, remote chat, CLI and TUI. Verify mobile narrow/wide layouts and source-preserving rich content. Record simulated, physical and untested cases separately.

## Current-document impact
After delivery, synchronize architecture, ownership, platform identity, recovery and presentation contracts. Document only verified platforms and workflows.
