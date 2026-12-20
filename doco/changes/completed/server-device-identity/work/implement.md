# Implementation design

## 1. Baseline and goals
At fcc68e7, e-client Fleet owns outgoing connections, tickets and retry, visitor uses QUIC directly, and e-server shared_session/gateway loads another Identity. e-runtime lan/storage and lan/keychain persist platform keys. No pending baseline edits. Replace the two owners without changing peer authentication.

## 2. Overall approach
Use the existing local Service as the only production owner of a root-scoped identity provider and of both sides of LAN transport. Move outgoing authenticated link management, pairing, continuation and connection recovery behind same-user IPC. Keep frontend presentation, subscriptions, drafts and effects client-side. Reuse the existing bounded stream codecs and workspace checks; never dispatch visitor data as local requests. Maintain crate layering; put shared wire types in e-runtime rather than introducing a client dependency in the service.

## 3. APIs and data model
A service-owned provider exposes an async get operation returning a shared Identity or an error. Synchronous store load/create and explicit macOS selection/import run off the async loop. Use a single-flight success cache, separate per service/root, no global identity, no private IPC fields or generic signing requests. Version the local protocol and use bounded local commands, status and scoped remote streams keyed to the originating owner, admitted link and mount lifetime. A dedicated owner connection carries status. Each admitted transport gets a fresh opaque handle; secondary connections carry scoped catalog requests, session frames or bounded resource bodies. Continuation credentials stay in the service. Preserve cancellation, backpressure, stale-generation fences and service lifecycle. Never serialize private identity material, including in diagnostics.

## 4. Algorithms and rules
Keep existing store formats and reference verification. Make local file selection explicit and durable on macOS, with a local management operation or documented service CLI requiring affirmative consent. Check owner, regular file, restrictive mode, size and links, use private staging and atomic publication. Derive and verify the fingerprint on reopen; publish the selection only after verification. Do not consult Keychain in selected file mode or silently create a replacement on damaged or missing selected storage. Preserve the existing item and reference on failed migration. Serialize competing creation/selection; prevent a running service from using a conflicting identity. Keep prior LAN wire, admission and trust policies unchanged.

## 5. Fixed decisions and discretion
The ownership boundary, opt-in, compatibility, failure policy and unchanged LAN wire are fixed. Exact internal names, IPC framing within existing limits, module splits and choice of explicit local opt-in surface are discretionary. Use the documented offline service CLI for explicit create versus import, under the same state-root lock as the running service. No packaging or live user migration.

## 6. Verification and documentation impact
Exercise both directions using isolated roots and real IPC/loopback, including repeated connections, failure and mount lifecycle. Use disposable macOS test stores; never operate on a real login keychain. Verify compilation, scoped tests, formatting, Clippy and Doco. Update current architecture, configuration and storage, runtime and adapters and relevant usage guidance to match the delivered boundary, including the file mode risk.
