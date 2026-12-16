# Unified tool observations

Target changes to [runtime](../../../../../specs/runtime-and-adapters.md), [presentation](../../../../../specs/presentation.md) and [storage](../../../../../specs/configuration-and-storage.md). Preserve existing backend eligibility, safe display limits and private snapshot policy.

## Common projection

Every supported native tool path MUST translate evidence into a typed call or result before creating presentation facts. A common operation MUST NOT require frontend provider detection. A provider-specific tool named like a builtin is not that builtin without qualified evidence. Supplied paths, ranges, changes, shell and metrics survive normalization; missing fields do not imply empty successful results.

- **A1 Equivalent observations.** Feed supported native read, write/edit, search/list and command observations through Pi, Codex, Antigravity, Claude, Cursor and both DSH paths as applicable. Equivalent evidence yields equivalent common verbs, operands, Preview seeds and terminal states. Cover sparse evidence, custom MCP names, true unknown shell versus explicit custom shell, and distinct Pwsh and Windows PowerShell. No new backend capability is required.
- **A2 Lifecycle.** Interleave calls and sparse updates, including a nested DSH call and multi-target changes. Confirm identity, ordering, enrichment, final state and single settlement through live and replay paths. Failed, cancelled, missing or truncated results must not turn into success. After retirement a reused native ID cannot inherit another binding's data.

## Storage and continuity

Durable operation and outcome MUST come from typed evidence independent of the availability or format of the display preview. Full fields remain confined to the already authorized local path, with prior backend-specific exclusions intact.

- **A3 Retrieval.** Record failed commands with distinct shell evidence, reopen, switch agents and query `kind=tool_summary`, `operation=command`, `shell=bash`, `status=failed`. Verify stable IDs, filtering before paging, legacy filter compatibility, unknown shell handling, explicit read grant and rejection after revocation. Search must not return bodies. Older records and snapshots remain readable without guessing new fields.
- **A4 Privacy and handoff.** With and without a successful snapshot write, test a sensitive operand, multiline output and a file mutation. Check compact IPC, replay, history exports, handoff and checkpoint input for leaks. Only a permitted local preview or specifically approved read exposes the corresponding private field. No recursive history retrieval, unauthorized raw capture, approval or tool replay. Confirm a checkpoint followed by a tool and an agent switch carries that later summary and ID once and retains earlier authorized retrieval.
