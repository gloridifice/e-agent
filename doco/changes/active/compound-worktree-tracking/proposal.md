<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-31T03:14:32Z completed-at=- archived-at=- -->
# compound-worktree-tracking

## Purpose
Agents often create or remove linked Git worktrees inside a shell script. Treating a whole script as one direct invocation misses creations and leaves stale counts when later commands fail.

## Scope and acceptance
Use observed worktree commands as hints for project reconciliation in foreground, delegated and background runs. Match compound additions to new Git registrations by path; permit a single unambiguous dynamic addition without competing creations. Keep direct creation evidence and explicit delegation adoption. Reconcile removals and moves even on failure, and check owned trees at run completion and reopen. No polling, shell interpreter, new storage format or client protocol.

Verify with real Git repositories: batch and variable adds, skipped adds, overlapping commands, cleanup with a later failure, external deletion and existing move and registration reuse cases. Update the Git worktrees interaction contract.

## Result
Implemented registration-based tracking and count reconciliation. The new batch regression failed before the fix. All four `e-server` tracking tests and 13 architecture tests passed. A Windows Git Bash smoke run verified batch and variable creation, heredoc handling, partial failures and external moves and removals. Formatting and scoped Clippy checks passed with existing warnings.
