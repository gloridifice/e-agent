# Execution tasks

- [x] 1.1 Audit producers, consumers, ownership and verification seams in parallel.
  - Acceptance: Record concrete files, symbols, invariants and omissions by domain in [implementation](implement.md) or linked inventory.
- [x] 1.2 Cross-review and revise the design before implementation.
  - Dependencies: 1.1
  - Acceptance: Resolve high-risk findings, close ownership and compatibility decisions and rerun Doco validation.
- [ ] 2.1 Migrate foreground execution and binding/recovery transitions under actor ownership.
  - Dependencies: 1.2
  - Acceptance: [Scenarios 3–4](specs/session-behavior.md). Demonstrate phase-specific ownership, qualified settlement, startup, handoff, stop, cleanup and stale-event handling.
- [ ] 2.2 Migrate submission and callback delivery; integrate guarded scheduling.
  - Dependencies: 2.1
  - Acceptance: [Scenarios 1–5](specs/session-behavior.md). Verify dispatch and consumption identity, queue priority, withdrawal, deferred steering, wake-up, hold release and no replay after uncertain results.
- [ ] 2.3 Centralize composer capabilities and integrate affected clients.
  - Dependencies: 2.2
  - Acceptance: [Scenarios 1, 2 and 6](specs/session-behavior.md). Verify idle plus background, pending previews, working, blocked and compacting input across supported surfaces without changing transport or preview semantics.
- [ ] 3.1 Verify the integrated change and reconcile documentation and overlapping work.
  - Dependencies: 2.3
  - Acceptance: [All scenarios](specs/session-behavior.md). Record targeted suites and realistic workflows, formatting, Clippy, compatibility, documentation and Doco checks. Identify any unverified paths before completion.

## Verification
1.1: Five independent read-only source audits, reconciled in the [inventory](inventory.md). Cross-checked `Transcript::busy`, `Scheduler::set_foreground`, actor order, master observer diff and Pi resume delta.

1.2: Independent cross-audit and source verification of speculative batch validation, callback overlap, queue Undo, resource lifetimes, Pi raw status and snapshots. [Design decisions](decisions.md) resolve the findings, including tool-step parity without widening LAN redaction. `doco check session-state-machines` passed with pending task warnings. No implementation checks run.
