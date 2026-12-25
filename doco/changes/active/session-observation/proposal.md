<!-- doco:lifecycle v=1 created-at=2026-12-25T02:34:51Z completed-at=- archived-at=- -->
# Read-only cross-session observation

## Purpose
Agents need to identify another application conversation and inspect its current progress and durable history without attaching, controlling, or messaging it.

## Scope and acceptance
Provide e_session_list/status/search/read on shared Pi and qualified MCP bindings. Discovery defaults to the exact current execution workspace, excludes self, sorts by last activity, resolves display titles with exact preference before substring, and returns ambiguous candidates with ID, workspace and time without guessing. Exact conversation IDs may identify other workspaces. Lists and history are bounded and pageable. Status samples live service state without commands to the target. Stored finalized messages and tool summaries use existing history exclusions; raw tool fields retain controller review, grants, immutable snapshot and run fencing. No control, submission, native resume, LAN catalog export or permission changes are included. Update current contracts and agent guidance; run scoped storage/service/companion checks and test audit. Leave this change active, uncommitted and unarchived as requested.

## Result
Implemented in the worktree; lifecycle remains active for parent review, with no commit or archive. Shared Pi and qualified MCP parents expose all four read-only tools with target-qualified grants, live metadata snapshots, bounded discovery/history pages and explicit ambiguous candidates. Current contracts and agent interaction guidance are synchronized. Scoped storage, service and companion validation passed, including the reproduced-and-fixed DSH history-copy regression. Hosted-provider, installed-native-CLI, rendered UI and LAN-device qualification remain deferred; this is not a claim of those acceptance results.
