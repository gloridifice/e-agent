<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-28T12:46:19Z completed-at=2026-12-28T14:56:05Z archived-at=- -->
# tool-catalog

## Purpose
Pi and managed MCP duplicate the descriptions and schemas for e tools. Parent prompts repeat field instructions, sometimes contradicting the wire contract. Make discovery cheap and keep the argument reference next to the registration it describes.

## Scope and acceptance
- Generate individual Pi and MCP declarations, the parent directory and `e_tool_help` from one Rust catalog. Keep native execution, approvals, callbacks and dynamic `e_capabilities` separate. Do not wrap tools in a generic invocation API or change third-party tools.
- A managed parent sees one short entry per registered tool even with optional guidance disabled. Respect Pi-only commands, Bot substitution, and bindings without managed tools. Keep behavioral policy separate from argument documentation.
- On first use, guide the agent to request help by exact tool name. Return types, requiredness, meanings and omission behavior, including nested arguments and operation-specific Bot help. Reject unavailable tools and unknown operations. Lookup must never launch work or confer permission.
- Verify registrations and lookup through both transports, switch behavior, isolation and existing direct calls. Update the parent prompt and bridge contracts. No persistent configuration change or new toggle.

## Result
The binding-scoped Rust catalog now supplies individual Pi and MCP tools, the mandatory directory and read-only `e_tool_help`. Argument details, including Bot operation rules, are separate from optional behavior guidance. No settings migration or new permission is required.

Verification: with optional injection off, isolated TUI runs against a loopback model using Pi 1.10.0 and Codex 0.178.0 matched all 19 and 16 directory entries respectively to native declarations. Both returned the same delegation reference, called `e_capabilities` directly and stored tool summaries and Preview snapshots. Codex omitted some length limits in its model-facing schemas; the reference retained them. Scoped prompt, observation, architecture and companion checks passed, as did `pi_shared` callback delegation and batches and `codex_native` shared children, Bot (MCP and Pi), callback delegation and shared Preview scenarios. Workspace formatting passed; `cargo clippy --all-targets` passed with existing warnings.
