# Startup rollback decision pending

## Assumption and observed behavior

Implementation design §4.2 asks the copied old Desktop worker to stop the new service before restoring the backup. §4.3 and the current IPC contract require matching versions before any request is dispatched. On a protocol-changing update, the old worker cannot send `ShutdownForUpdate` to a new service that already started. Cleanup in the restarted Desktop alone cannot cover a crash. Releasing the maintenance lock before startup also lets other clients attach to the candidate and become legitimate shutdown blockers before rollback.

## Affected work

Tasks 1.2, 1.3 and 2.1 are blocked. The independently implemented local IPC foundation does not require a cross-version exchange. No full-bundle worker, UI, or rehearsal behavior has been enabled.

## Recommendation

Keep the canonical state-root maintenance fence until startup is confirmed. Validate the signed candidate with the new Desktop and a private, health-only candidate service that cannot admit application work and exits on loss of its owning process or control channel. Choose whether to validate against a disposable state root (simpler, but does not verify the user's actual store) or design a fenced check of the canonical store. In either case, require candidate exit before rollback and test a crash after it has bound but before `desktop.ready`, across different IPC versions. Ordinary local IPC should stay strictly version-matched, and no process should be force-killed.

Design-owner approval is needed before changing the startup and rollback sequence or its acceptance test.
