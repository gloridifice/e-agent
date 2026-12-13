# Implementation design

## 1. Baseline and goals
At d106e5e delegation/bridge/mcp.rs always lists dsh, Pi subagents.mjs never does, and actor/tasks.rs gates on Windows and EAGENT_EXPERIMENTAL_DSH_ACP. The separate ACP migration remains out of scope.

## 2. Overall approach
Own eligibility once on the service side. Pass the resolved policy to the companion through a binding-scoped, non-secret launch input. Keep e-runtime and TUI provider-neutral; do not make advertised enum the authorization check.

## 3. APIs and data model
Keep the four tool names and argument shapes. A supported but unavailable target still has an actionable reason. Existing non-shared callers must not gain unqualified DSH support.

## 4. Algorithms and rules
Resolve the gate consistently at service/bridge launch and use the same set when admitting tasks. Preserve task identity, run fences, workspace and permission rules. No credentials in capability output.

## 5. Fixed decisions and discretion
Fixed: unsupported DSH is omitted from eligible enums, not merely rejected later. Local helper and cross-language serialization choices are discretionary. No changes to independent ACP migration tasks.

## 6. Verification and documentation impact
Exercise schema and actual validation with deterministic fixtures. Codex replacement history matching is independently fixed by doco:reliable-adapter-fixtures; integrated shared-children verification follows both. Clarify current delegation docs.
