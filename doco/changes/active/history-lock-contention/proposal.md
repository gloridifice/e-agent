<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-30T03:17:06Z completed-at=- archived-at=- -->
# history-lock-contention

## Purpose
An external read cursor can hold a rollback-journal shared lock across tool completion. A failed commit can then retire the live binding and prevent task recovery. Brief competing writes can also outlast the old SQLite wait.

## Scope and acceptance
At the normal e-agent-store writer boundary, require verified WAL after successful validation and any schema migration. Keep FULL synchronization. Document local sidecar and backup requirements in the storage contract. Use SQLite's bounded busy wait, not replay of jobs, transactions or native work. Keep the single worker and bounded queue. No schema bump, service policy change, configuration, live database maintenance or repair of prior failures.

Verify with independent connections in temporary state roots:

- A pinned read snapshot does not prevent transcript commits or task recovery. New readers see those commits.
- A competing writer held for about 1–2 seconds allows one commit after release. A sustained lock returns a SQLite error without a delayed write.
- Supported rollback stores retain data and transition on writer open only. Inspection and startup hot-journal recovery do not opt in or migrate. Foreign and unsupported stores retain their journal mode and errors.

## Result
Pending — not completed.
