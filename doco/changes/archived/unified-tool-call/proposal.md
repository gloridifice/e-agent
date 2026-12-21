<!-- doco:lifecycle v=1 created-at=2026-12-16T06:13:33Z completed-at=2026-12-16T09:38:59Z archived-at=2026-12-21T07:30:06Z -->
# unified-tool-call

## Purpose
Adapters currently choose tool labels and assemble presentation records independently. History then infers the operation from optional Preview data. Equivalent calls can look different or lose their meaning when a preview is absent. Introduce one typed observation layer before presentation so a new backend only translates native evidence.

## Scope and acceptance
- Normalize calls, results and lifecycle updates across Pi, Codex, Antigravity, Claude, Cursor and DSH (bridge and ACP). Represent reads, writes, edits, commands with shell identity, searches, listings and custom tools without inventing missing details.
- Use one projection for TUI and desktop data. Equivalent operations produce the same verb, operand rules, Preview and outcome given equivalent evidence. Preserve native IDs, nesting, multi-target changes, partial updates and backend-specific review boundaries.
- Derive durable summaries, authorized snapshot metadata, retrieval and conversation handoff from the same operation, not UI labels. A failed command can be found by canonical operation, shell and status after reopen and agent switch. Preserve existing filters and legacy records. Unavailable shell or output is not inferred.
- Keep raw fields private, limited to already permitted local capture and explicitly granted reads. No raw data in ordinary IPC, public history or model handoff. Keep original Preview and copy fidelity. No new tool execution, approvals, backend support, compaction algorithm or provider wire changes.
- Verify all supported adapter paths, privacy, legacy compatibility and joint operation with conversation checkpoints before completion.

## Result
Delivered shared typed tool observations for six agents across seven protocol paths. History, search and handoff use stable operation and outcome metadata without exposing review-only arguments or retrieval responses. Independent review found five defects in classification, settlement and privacy. Each was reproduced and fixed. The final verification passed 104 scoped server tests, 12 architecture checks, Windows DSH ACP and five native protocol suites, including cross-agent retrieval after restart. These checks do not certify hosted account access.
