# Implementation design

## 1. Baseline and goals
At 5160da77, inspect crates/e-runtime/src/tool_observation.rs, crates/e-server/src/native_acp/tool.rs, backends/dsh/acp.rs, permissions, client and local frontends. The design starts from a clean branch. Generic DSH tool observations lose command context. The UI cannot explain missing details or why an ordinary native request still needs review.

## 2. Overall approach
Normalize typed tool observations, availability and review reasons for all clients. Keep approval evidence independent, maintain the existing scope of authority and explicit native restrictions.

## 3. APIs and data model
Reuse existing typed ToolCall/ToolInvocation. Distinguish unavailable, withheld and present operands at the capture boundary. Project safe command summaries and Preview from the same bounded captured facts; handle sparse completion by scoped ID. Model the actual DSH other-kind protocol. Keep broker policy central, with explicit review reasons.

## 4. Algorithms and rules
Do not infer authorization from titles, UI strings or redacted fields. Preserve current non-disclosure rules; no raw argument dumps. Never grant an unverified request. Prefer compatible optional additions, no persistent migration. Keep permission and presentation policy separate.

## 5. Fixed decisions and discretion
Preserve IPC and existing history compatibility. No new implicit grants or submission retries. Names and internal module layout are discretionary. All data paths stay bounded; prefer direct Rust values. Blocked: none.

## 6. Verification and documentation impact
Verify synthetic DSH other-kind events against installed native shape, approval levels, pending withdrawal, late updates, Preview/restore and private field exclusion. The integration owner updates current architecture, runtime contracts and affected guides after verification.
