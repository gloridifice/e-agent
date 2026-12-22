# Execution tasks

- [x] 1.1 Implement parent-only task admission and consistent agent-facing guidance.
  - Design: [implementation](implement.md)
  - Acceptance: Both native bridges support follow-up delegation without a new user message. Managed children have no delegation authority.

- [x] 2.1 Verify admission, isolation and update current contracts.
  - Dependencies: 1.1
  - Acceptance: Verify actual callback entry, idempotence, rejection outside admitted work and independent session isolation.

## Verification
Verification: Integrated Pi callback-delegation passed three consecutive runs after identifying the original child by ID instead of backend. The full Pi receipts and Codex operations scenarios passed in the offline gate, including callback scope, deduplication and standalone separation. Pi companion tests passed. The service withholds its task bridge from all managed children; provider-native child-tool suppression outside Pi and Codex remains unverified.
