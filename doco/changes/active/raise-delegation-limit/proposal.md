<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-14T03:04:41Z completed-at=- archived-at=- -->
# raise-delegation-limit

## Purpose
The shared three-task cap limits parallel work across conversations.

## Scope and acceptance
Raise the managed task limit per state root to 16. Report 16 through capabilities, admit 16 active tasks and reject the seventeenth. Keep existing state counting and Pi's standalone tool unchanged. No new configuration or waiting queue.

## Result
Managed admission and capability reporting share the new limit of 16. The storage contract reflects the change. `cargo test -p e-server storage::tests:: --lib` passed all six tests, including admission across two conversations and rejection of task 17. `cargo fmt -p e-server -- --check` passed.
