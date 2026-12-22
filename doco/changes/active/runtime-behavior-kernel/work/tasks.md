# Execution tasks

- [x] 1.1 Introduce e-agent-kernel for deterministic shared timing, progress, settlement and recovery. Wire it into production turns across all six routes, not a parallel test model.
  - Design: [implementation](implement.md)
  - Acceptance: Compute remaining budget from monotonic deadlines. Establish stage limits under the outer budget, including slow Cursor and DSH. Preserve cancellation speed. Reconcile turn evidence once, keep unknown work held and require cleanup proof; no replay. Reduce vendor branching at the service using typed evidence. Keep serialization stable.

- [x] 2.1 Verify integration and synchronize current documentation
  - Dependencies: 1.1
  - Acceptance: Check deterministic timer and transition boundaries, cancellation, stale events, detached recovery, six-route parity and delayed ACP startup.

## Verification
Verification: The integrated `node tools/runtime-qualify.mjs offline` run passed the kernel transition tests, both 32-second startup cases, six deterministic protocol paths, recovery and handoff scenarios. `cargo test --locked -p e-agent --test pi_shared -- parity` passed the five cross-agent targets. This does not establish installed Cursor cold-start latency. Updated the runtime contract, architecture and development guide.
