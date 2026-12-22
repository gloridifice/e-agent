# Implementation design

## 1. Baseline and goals
At 5160da77, inspect crates/e-server/src/shared_session/actor, backends, delegation/child and crates/e-runtime/src/lifecycle.rs. The design starts from a clean branch. Each worker and the host separately interpret deadlines and operation outcomes, making cancellation and recovery inconsistent.

## 2. Overall approach
Introduce e-agent-kernel for deterministic shared timing, progress, settlement and recovery. Wire it into production turns across all six routes, not a parallel test model.

## 3. APIs and data model
Use concrete domain enums and synchronous transitions over scoped Binding and OperationId observations. Drive effects from the existing async owners; no new task per event. Keep protocol request identities local. Manage worker launch budgets across parent, switch, delegation and side questions; separate metadata and human review clocks.

## 4. Algorithms and rules
Compute remaining budget from monotonic deadlines. Establish stage limits under the outer budget, including slow Cursor and DSH. Preserve cancellation speed. Reconcile turn evidence once, keep unknown work held and require cleanup proof; no replay. Reduce vendor branching at the service using typed evidence. Keep serialization stable.

## 5. Fixed decisions and discretion
Preserve IPC and existing history compatibility. No new implicit grants or submission retries. Names and internal module layout are discretionary. All data paths stay bounded; prefer direct Rust values. Blocked: none.

## 6. Verification and documentation impact
Check deterministic timer and transition boundaries, cancellation, stale events, detached recovery, six-route parity and delayed ACP startup. The integration owner updates current architecture, runtime contracts and affected guides after verification.
