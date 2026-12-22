# Execution tasks

- [ ] 1.1 Unify executable architecture checks, shared conformance scenarios, replay, native and frontend evidence, performance baselines and release gating. Keep unobserved outcomes visible.
  - Design: [implementation](implement.md)
  - Acceptance: Separate fixtures, captured replays, real CLI loopback and rendered review. Require explicit evidence for Pass and nonzero certification on missing required outcomes. Maintain A01-A12; A13 startup, A14 settlement, A15 tool semantics, A16 permissions, A17 presentation/history, A18 recovery, A19 protocol fidelity, A20 performance.

- [ ] 2.1 Verify integration and synchronize current documentation
  - Dependencies: 1.1
  - Acceptance: Run the offline entry point and negative gate checks. Show that missing native or visual evidence cannot produce certification. Check no network inference by default.

## Verification
Pending implementation and integrated verification.
