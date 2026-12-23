# Execution tasks

- [ ] 1.1 Define the worker-private feature contracts and the neutral operation outcome mapping.
  - Design: [implementation](implement.md#3-apis-and-data-model)
  - Acceptance: Typed required and optional slots, common missing-handler behavior, exclusive contexts and nonfatal refusals satisfy [scenarios 1 and 4](specs/worker-dispatch.md#acceptance-scenarios). The runtime handle exposes no feature registry.

- [ ] 1.2 Route Pi and Codex input, interruption, steering and withdrawal through the shared dispatcher.
  - Dependencies: 1.1
  - Acceptance: Preserve immediate Pi steering and withdrawal confirmation, Codex native correlation and unsupported withdrawal. Pending commands do not block interrupt or shutdown. Verify [scenarios 1, 3 and 4](specs/worker-dispatch.md#acceptance-scenarios).

- [ ] 1.3 Register the remaining adapters and native operations explicitly.
  - Dependencies: 1.2
  - Acceptance: Pi, Codex, Claude Code, Cursor, Antigravity and DSH each declare a complete table. Missing operations use common refusal without native writes, not per-adapter stubs. Preserve native handshake and execution restrictions under [scenarios 1 and 5](specs/worker-dispatch.md#acceptance-scenarios).

- [ ] 2.1 Replace service implementation probes with correlated outcome handling.
  - Dependencies: 1.3
  - Design: [dispatch and recovery rules](implement.md#4-algorithms-and-rules)
  - Acceptance: No server feature lookup or backend implementation whitelist for migrated operations. Retain authority checks, block retry loops, distinguish non-delivery from uncertainty and preserve stop and withdrawal behavior under [scenarios 2–5](specs/worker-dispatch.md#acceptance-scenarios).

- [ ] 2.2 Verify the integrated change and synchronize current contracts.
  - Dependencies: 2.1
  - Acceptance: Cover [all scenarios](specs/worker-dispatch.md#acceptance-scenarios). Run scoped Pi shared steering and Codex shared-steering checks, remaining adapter service checks, available isolated native workflows, workspace formatting and Clippy. Record gaps separately. Synchronize architecture and runtime specs with delivered behavior and run `doco check worker-adapter-features`.

## Verification
Implementation and behavioral verification are pending. Record actual commands, results and unavailable environments here during execution.
