<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:25Z completed-at=- archived-at=- -->
# Align managed delegation targets across parents

## Purpose
Pi and MCP tools disagree on DSH even when the actor has resolved the platform and experimental gate.

## Scope and acceptance
- Derive the supported target set from a common policy for capabilities, validation and Pi and MCP tool schemas. Default: Codex, Pi and Antigravity. Add DSH only on Windows with the experimental service flag enabled.
- Distinguish eligible targets from missing executables. Reject unsupported calls server-side. Check any manual target lists for consistency with their existing supported scope.
- Verify the default Codex parent tool contract, gated DSH eligibility and both schema paths. Do not switch default DSH transport or expand who can delegate.

## Result
Pending — not completed.
