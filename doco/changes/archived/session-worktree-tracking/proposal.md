<!-- doco:lifecycle v=1 created-at=2026-12-16T07:20:24Z completed-at=2026-12-16T08:46:38Z archived-at=2026-12-21T07:29:01Z -->
# Passive session worktree tracking

## Purpose
A child can finish while a linked checkout still contains work. Show which conversations own outstanding checkouts without making e their creator or requiring a connected frontend.

## Scope and acceptance
- Observe native command evidence for Git worktree add, move, remove and prune. Reconcile against Git, not incidental command output. Keep one durable owner per linked path, including child-created paths attributed to the parent with child provenance. Do not claim unrelated checkouts.
- Explicit delegation adopts an unowned linked checkout, never steals ownership and shows temporary use until settlement, independent of result delivery. Inherited launches need no association. Reopen and reconnect restore counts.
- Missing Git, damaged metadata and tracking failures are advisory. Retain records on failed queries. Keep existing local execution directories usable; reject missing directories, ambiguous selectors and known foreign projects without redirecting work.
- Expose status to both clients. In the desktop tree show nonzero counts and live agent rows with status, name and optional branch (directory fallback). Use passive animated labels, giving way to existing hover controls. No worktree nodes, Git mutations, merge checks or shell sandboxing.

## Result
Delivered passive session ownership and live delegation labels to both clients. Tracking uses direct command evidence and Git registrations, not shell expansion guesses or workspace changes. The merged implementation passed scoped storage, IPC, frontend and native integration checks. Independent review findings were reproduced and addressed, including a final regression test for external removal, registration reuse and immediate movement. Clippy completed with warnings.
