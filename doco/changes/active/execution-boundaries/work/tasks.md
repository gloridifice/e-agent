# Execution tasks

- [ ] 1.1 Replace the child-specific launch contract and migrate adapters, normal callers and fixtures.
  - Acceptance: [Scenarios 1–3](specs/execution.md#acceptance-scenarios); Codex enforces and confirms the boundary, Pi uses one lifecycle, Claude checks tool exposure and unsupported combinations cannot launch unbounded.
- [ ] 1.2 Integrate the opt-in managed-task selection and capability checks across both bridges and task admission.
  - Dependencies: 1.1
  - Acceptance: [Scenarios 1 and 4](specs/execution.md#acceptance-scenarios), including refusal followed by a normal request without loss of the parent.
- [ ] 2.1 Synchronize delivered contracts, verify the assembled candidate and obtain independent S acceptance.
  - Dependencies: 1.1, 1.2
  - Acceptance: [Scenario 5](specs/execution.md#acceptance-scenarios), plus doco:permission-levels acceptance, before integration. Keep both packages active.

## Verification
Pending implementation and independent acceptance.
