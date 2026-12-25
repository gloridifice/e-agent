<!-- doco:lifecycle v=1 created-at=2026-12-25T01:59:20Z completed-at=2026-12-25T03:44:59Z archived-at=- -->
# Windows full-bundle desktop updates

## Purpose

Signed Windows x64 releases already publish both `UPDATER_*-client.zip` and `UPDATER_*-full.zip` (covering `e-desktop.exe`, `e.exe`, speech helpers, `e-server.exe`, `vcruntime140.dll`, and licenses), but the in-app updater only replaces `e-desktop.exe` and rejects any release that changes `e-server.exe`, companion executables, or the local IPC protocol. In practice, most releases touch the server or CLI, forcing users to manually download and run the installer.

This change delivers a maintainable, coordinated full-bundle update architecture for Windows x64 so in-app updates can safely upgrade the entire managed bundle without leaving mixed-version binaries or force-killing active agent work.

## Scope and acceptance

- **Update classification**: Keep `ClientOnly` updates (`UPDATER_*-client.zip`) when the service and `ipcVersion` are unchanged so running `e-server` work is untouched. Automatically select `FullBundle` updates (`UPDATER_*-full.zip`) whenever `e-server.exe`, `vcruntime140.dll`, or `ipcVersion` changes (including skipped releases). Continue verifying Ed25519 signatures, monotonic versions/revisions, allowlisted archive contents, and SHA-256 digests.
- **State-root maintenance fence**: Add a state-directory maintenance lock in `e-runtime::local_ipc` honored by both `Endpoint::listen` and `Endpoint::connect_or_launch` so no client or launcher can spawn or bind `e-server` while managed files are being replaced.
- **Coordinated service inspection and graceful shutdown**: Add local-only same-user IPC requests (`InspectService` and `ShutdownForUpdate`) in `e-runtime` / `e-server` / `e-client`. `e-server` identifies its executable path, active non-idle conversations, and other connected clients (using OS peer PIDs plus active remote links). For a full-bundle update, reject updates targeting a foreign `e-server` installation, block when active work or other clients are present, and otherwise freeze admission and exit `e-server` cleanly before file replacement. Never force-kill processes.
- **Transactional multi-file replacement and rollback**: Generalize the Desktop update worker from single-file replacement to a multi-file transaction over all changed managed files (binaries and licenses). Pre-check file lockability before mutating anything, back up every replaced file, swap atomically on the same NTFS volume via `MoveFileExW`, and roll back the complete backup set if any swap step fails or if the restarted build fails startup verification (including new `e-server` readiness on full-bundle updates). Best-effort refresh the per-user Inno Setup `DisplayVersion` registry entry when applicable.
- **Desktop UI & rehearsal**: Inform the user in the update confirmation menu when a full-bundle update will restart the local service, surface live service blockers before closing Desktop, and preserve existing tab/draft checkpointing. Extend scoped unit/integration tests and the local update rehearsal script to cover full-bundle upgrades and rollback.
- **Baseline transition**: Already-shipped builds (such as 0.4.1 and 0.4.2) lack the maintenance lock and shutdown IPC; the first release carrying this change acts as the new baseline (installed manually once), after which subsequent full-bundle releases upgrade in-app.
- **Non-goals (deferred to follow-up / `doco:windows-desktop-updates`)**: Cross-backend automatic interruption and post-restart work resumption (recovery ledger), automatic cross-client disconnect/restart, patch deltas, and Windows service installation.

## Result

Delivered on Windows x64. Client-only updates leave the local service running. Full-bundle updates stop the idle, same-installation service, replace the changed bundle files, and keep the canonical state root fenced until the restarted Desktop confirms startup after a disposable service probe. Failed replacement or startup restores the backed-up files when safe, without force-killing processes.

A signed native Desktop rehearsal replaced Desktop, CLI and service together. Scoped tests also verified rollback after a real probe bound with a different IPC version. Older releases still require a one-time manual baseline installation. Automatic interruption and resumption remain deferred.
