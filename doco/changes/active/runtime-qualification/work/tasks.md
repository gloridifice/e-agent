# Execution tasks

- [x] 1.1 Unify executable architecture checks, shared conformance scenarios, replay, native and frontend evidence, performance baselines and release gating. Keep unobserved outcomes visible.
  - Design: [implementation](implement.md)
  - Acceptance: Separate fixtures, captured replays, real CLI loopback and rendered review. Require explicit evidence for Pass and nonzero certification on missing required outcomes. Maintain A01-A12; A13 startup, A14 settlement, A15 tool semantics, A16 permissions, A17 presentation/history, A18 recovery, A19 protocol fidelity, A20 performance.

- [x] 2.1 Verify integration and synchronize current documentation
  - Dependencies: 1.1
  - Acceptance: Run the offline entry point and negative gate checks. Show that missing native or visual evidence cannot produce certification. Check no network inference by default.

## Verification
Verification: `node tools/runtime-qualify.mjs offline` passed 19 cases on 464d0a4f; `certify` rejected the incomplete run. Independent review found a default-suite fallback and an unreachable positive verdict. A misspelled DSH flag now fails rather than running the default suite. `node --test tools/acceptance/runtime-qualification.test.mjs tools/acceptance/desktop-plan.test.mjs` passed 10 tests including complete synthetic review evidence, changed artifacts and missing automated checks. See the testing guide for the separate review procedure. These checks verify the gate, not product certification.
