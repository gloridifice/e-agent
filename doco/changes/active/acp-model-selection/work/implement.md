# Model routes

## Baseline and goals
On clean `23a5cca9`, Cursor discovery publishes CLI IDs but `Session::route` checks ACP config values. The desktop live catalog filters DSH before discovery and rejects exact routes. Claude transport allows 2.1.330 only for usage and discovery returns a single idle model. A picker selection should work on first send.

## Overall approach
Each e-server adapter owns native identity, parameter mapping and confirmation. Use bounded detached metadata only outside a conversation. Preserve enabled-agent filtering and retry, and let live metadata supersede provisional lists. For Claude Code, use SDK controls with safe initialization; distinguish selectable aliases from confirmed identities, retaining context suffixes and rejecting ambiguous matches. Qualify discovery and conversation separately from MCP registration.

## APIs and data model
Use the existing runtime model descriptors and selections as the frontend boundary. Update both IPC peers together if the attach shape changes. Check cached identities, marks and startup preferences against supported routes; no destructive preference migration.

## Algorithms and rules
On activation or a route change confirm the requested model and any explicit effort before delivering input. Reject mismatches rather than substituting a default. Preserve default-only access when exact selection is unavailable.

## Fixed decisions and discretion
Keep opaque options intact unless native evidence supports a reversible mapping. Never infer availability from display names. Adapter-specific parsing is local. No change to controller, trust, execution or authentication policy.

## Verification and documentation impact
The debug acceptance runner compares detached discovery, persisted Desktop catalog projection and fresh native idle sessions. Use Pi's state fence for a complete directory and correlated switch confirmation. Codex 0.178.0 independently rejected thread/settings/update with -32600 without experimentalApi and acknowledged the same request with it. Negotiate that capability for shared model control even without additional context; keep ordinary child launches unchanged. It verifies explicit route samples before any prompt and accepts independently observed native directories as a separate oracle. Record the CLI version and report missing evidence rather than implying success. Keep authorized live inference separate. Update the testing guide, acceptance skill and affected runtime and interaction contracts.
