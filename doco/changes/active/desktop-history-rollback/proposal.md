<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-18T01:49:12Z completed-at=- archived-at=- -->
# desktop-history-rollback

## Purpose
An interrupted SQLite write can leave a hot rollback journal. The first read-only catalog lookup then aborts live Desktop startup before SQLite gets a chance to recover the last committed history.

## Scope and acceptance
- Let live Desktop request storage recovery only for `SQLITE_READONLY_ROLLBACK`. Use SQLite's own locking and rollback on the existing private database, without creating a database, migrating the schema or manually removing journals.
- Resume normal read-only inspection after recovery. Propagate other failures and keep CLI inspection strictly read-only. No format change or repair of corrupt data.
- Reproduce the failure with an interrupted transaction in isolated storage. Verify that the committed state survives, uncommitted changes disappear and subsequent read-only inspection succeeds.

## Result
Pending — not completed.
