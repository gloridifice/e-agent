<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-22T10:11:37Z completed-at=- archived-at=- -->
# claude-write-paths

## Purpose
Claude Code can normalize file paths before asking for permission. Exact JSON comparison rejects equivalent requests and direct-parent checks reject writes into new folders.

## Scope and acceptance
Correlate Edit and Write paths relative to the binding workspace while matching all other arguments exactly. Allow Write under missing directories with a verified existing ancestor. Distinguish stale requests, changed arguments and workspace refusals. Exercise the existing service fixture and isolated native path matrix. Do not expand tool availability or grant persistent permissions.

## Result
Pending — not completed.
