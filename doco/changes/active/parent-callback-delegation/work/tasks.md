# Execution tasks

- [ ] 1.1 Implement parent-only task admission and consistent agent-facing guidance.
  - Design: [implementation](implement.md)
  - Acceptance: Both native bridges support follow-up delegation without a new user message. Managed children have no delegation authority.

- [ ] 2.1 Verify admission, isolation and update current contracts.
  - Dependencies: 1.1
  - Acceptance: Verify actual callback entry, idempotence, rejection outside admitted work and independent session isolation.

## Verification
Pending integrated checks.
