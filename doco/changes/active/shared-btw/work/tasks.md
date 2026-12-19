# Execution tasks

- [ ] 1.1 Add typed protocol, durable ordered display records and isolation.
  - Acceptance: Pending, completed, failed and interrupted rows replay in place; forward history, model selection and retrieval omit both halves.
- [ ] 1.2 Run independent restricted requests on the session actor.
  - Dependencies: 1.1
  - Acceptance: Use the confirmed route and frozen context. Three concurrent workers settle out of order without steering, mutating, escalating, creating tasks or waking the parent. Reject unsupported launches and a fourth request.
- [ ] 2.1 Route both clients through the service and retire the old Pi question path.
  - Dependencies: 1.2
  - Acceptance: Completion, validation, draft retention, grouped Desktop rendering, copy, animation, stable reading position and TUI replay follow #27.
- [ ] 3.1 Synchronize current contracts, run scoped checks and obtain independent S acceptance.
  - Dependencies: 2.1
  - Acceptance: Verify #27 workflows, review failures and record evidence and platform limits.

Blocked: none
