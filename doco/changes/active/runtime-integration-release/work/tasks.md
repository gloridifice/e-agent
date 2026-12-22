# Execution tasks

- [x] 1.1 Integrate the runtime changes, validate dependency direction and real interaction, record open qualification gaps, and deliver isolated matching Desktop, server and terminal binaries.
  - Design: [implementation](implement.md)
  - Acceptance: Review cross-branch changes before merging. Preserve controller identity, uncertainty barriers, historical records, drafts and native access limits. Use isolated local test state and matching binaries. Do not modify running previews or make paid requests.

- [ ] 2.1 Verify integration and synchronize current documentation
  - Dependencies: 1.1
  - Acceptance: Independent acceptance on integrated code, baseline comparison, scoped regressions, workspace formatting and Clippy, fresh build, isolated startup and final diff audit.

## Verification
Verification: Integrated dependency graph, scoped native and deterministic checks, workspace formatting and Clippy with warnings. Independent Windows acceptance on 464d0a4f confirmed the three DSH composites. The initial timing sample was insufficient for a regression claim. Its scenario-selection and certification findings were addressed in b06bd45a. The subsequent callback change passed the 19-case offline gate on afef7adf. Full release qualification remains blocked: no isolated native Cursor or Antigravity success driver, incomplete cross-client coverage and no controlled full performance baseline. Ship only an isolated test candidate.
