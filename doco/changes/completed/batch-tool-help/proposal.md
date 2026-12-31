<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-31T08:46:25Z completed-at=2026-12-31T09:29:47Z archived-at=- -->
# batch-tool-help

## Purpose
An agent preparing to use several E tools must currently request help separately for each one. Let it look up several entries in one call and receive one tool-result message, without changing the single-tool interface.

## Scope and acceptance
Keep `e_tool_help({name, operation?})` and return the reference directly for a single query, with tool-specific availability and limits where relevant. Alternatively accept a nonempty `tools` array of `{name, operation?}` objects. Reject mixed forms, empty arrays and malformed request structures. Resolve each entry against the caller's registered catalog using the same operation rules and field descriptions as a single lookup. Do not invoke tools, grant access or combine separate calls.

For example, `{"tools":[{"name":"e_delegate"},{"name":"e_command"},{"name":"e_memory","operation":"recall"}]}` returns one message containing a `results` array in request order. Each entry echoes the requested name and optional operation and carries either `help` or `error`. Preserve duplicates. Unknown or unavailable tools and unsupported operations produce local errors without hiding valid results or exposing unregistered schemas.

Verify on managed Pi and MCP that a mixed batch produces exactly one tool result, successful entries match standalone lookups, and repeated names with distinct operations remain distinguishable. Check unchanged single lookups, malformed requests and restricted catalogs. Update the shared schema, first-use guidance and runtime contract at delivery: recommend one batch when several lookups are known in advance, then call the registered tools directly.

Remove `e_capabilities` and its first-use requirement on both transports. Custom prompts that call it must request help for the relevant tools instead. Include current targets, permission and capacity limits, and Bot route restrictions only in help for the corresponding registered tools. Keep submission-time checks authoritative and verify restricted Bot and memory catalogs.

## Result
Delivered ordered batch help in one Pi or MCP tool result, with independent lookup errors and the direct single-query response preserved. Tool-specific help now reports applicable limits and routes instead of a separate capabilities call. The catalog, guidance and contracts reflect the change.

## Verification
Managed Pi and Codex MCP fixtures passed for delegation, mixed and malformed lookups, duplicate entries, grouped tasks, project memory, restricted Bot roles and background work. Six Pi companion tests, workspace formatting and the Doco check also passed.
