<!-- doco:lifecycle v=1 created-at=2026-12-14T02:24:03Z completed-at=2026-12-21T08:02:39Z archived-at=2026-12-21T08:02:43Z -->
# tool-preview-snapshots

## Purpose
Avoid retaining file contents, edits and command output in every attached UI and replay queue. Preview should show the actual captured tool data, even after the workspace changes or the service restarts.

## Scope and acceptance
Store immutable conversation-scoped tool snapshots on the server and deliver bounded labels and opaque references over local IPC. Both native frontends should read snapshots on demand and discard inactive preview data. Preserve target names for edits. Keep older history usable without snapshots, keep snapshot data out of model handoff, and remove snapshots with the conversation. Test with an isolated service and state root. Excludes reconstructing old outputs, changing native provider capture limits and archiving ordinary messages.

## Result
Delivered immutable conversation-scoped tool snapshots, bounded IPC references and on-demand preview loading in Desktop and the terminal. Isolated service fixtures verified live capture, replay, reopening and deletion; scoped storage, runtime and frontend tests, workspace formatting and Clippy passed. An isolated Windows desktop and sibling service launched against a temporary state root. Manual interaction and resident memory measurements were not performed; viewport paging of bounded blobs remains deferred.
