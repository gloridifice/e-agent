# Windows desktop distribution and coordinated updates

## Purpose

Ship e Desktop on Windows without requiring a Rust toolchain. A desktop-only fix must not interrupt work on the shared service. A service upgrade must stop all work before replacing files and let the user choose whether to continue it afterwards.

## Scope and acceptance

- Publish a Windows x64 portable ZIP and per-user Inno Setup installer on stable GitHub Releases alongside existing CLI archives. Bundle Desktop, TUI, server and updater. Offer optional portable data and opt-in PATH registration. Preserve user data on upgrade and uninstall.
- Keep the workspace release version. Assign independently increasing client and server revisions, distinct from IPC compatibility. Reuse unchanged components and publish signed component identities, sizes and digests. Reject untrusted or regressive updates.
- Check periodically without blocking the UI. Show an update button beside Settings only when actionable or in progress. One click downloads; another after verification opens a themed restart menu. Never silently install.
- Client-only updates preserve the running service, accepted work and desktop state. A service change with work offers cancel, restart and resume, or restart without resuming. Both restart modes freeze dispatch, checkpoint and confirm all work stopped across the service before shutdown. Never force past unresolved work. Block other connected clients in the first release.
- Restore drafts, layout and history in either mode. Resume only eligible interrupted work and ordered queues on request, including detached sessions. Otherwise retain paused work. Never replay uncertain effects or approve on the user's behalf.
- Verify both package types, actual signed test-release upgrades, skipped versions, interruption and recovery failures, and interrupted file replacement before stable rollout.

No background Windows service, patch deltas, prerelease channel, forced upgrades, automatic cross-client restart or paid Authenticode certificate in this iteration. External agent installations and credentials are not bundled.

## Result

Pending — not completed.
