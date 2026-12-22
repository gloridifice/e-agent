# Implementation design

## 1. Baseline and goals
At 5160da77, inspect tools/accept.mjs, tools/desktop-accept.mjs, tools/acceptance, crates/e-agent/tests and crates/e-server/tests. The design starts from a clean branch. Existing isolated tests and nominal tool events cannot certify an installed adapter or a rendered outcome.

## 2. Overall approach
Unify executable architecture checks, shared conformance scenarios, replay, native and frontend evidence, performance baselines and release gating. Keep unobserved outcomes visible.

## 3. APIs and data model
Compose existing drivers rather than duplicate them. Add e-agent-conformance for shared Rust checks as useful. Associate scenario outcomes with adapter, version, mode, contract ID, frontend, commit and evidence. Verify the planned dependency graph from cargo metadata. Keep raw provider data outside reports.

## 4. Algorithms and rules
Separate fixtures, captured replays, real CLI loopback and rendered review. Require explicit evidence for Pass and nonzero certification on missing required outcomes. Maintain A01-A12; A13 startup, A14 settlement, A15 tool semantics, A16 permissions, A17 presentation/history, A18 recovery, A19 protocol fidelity, A20 performance.

## 5. Fixed decisions and discretion
Preserve IPC and existing history compatibility. No new implicit grants or submission retries. Names and internal module layout are discretionary. All data paths stay bounded; prefer direct Rust values. Blocked: none.

## 6. Verification and documentation impact
Run the offline entry point and negative gate checks. Show that missing native or visual evidence cannot produce certification. Check no network inference by default. The integration owner updates current architecture, runtime contracts and affected guides after verification.
