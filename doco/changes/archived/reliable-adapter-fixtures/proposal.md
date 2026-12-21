<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-13T10:57:26Z completed-at=2026-12-13T11:13:06Z archived-at=2026-12-21T07:28:24Z -->
# Exercise real attachment and history semantics in native fixtures

## Purpose
The Antigravity managed harness assumes an immediate binding on initial replay. The Codex simulator matches historic text as the current request after fresh recovery.

## Scope and acceptance
- Validate live reattachment to the same conversation and binding through the documented replay or explicit replacement snapshot protocol. Retain child settlement assertions.
- Identify the current Codex replacement request separately from its history. Keep parent/child approval, endpoint retirement, ownership and schema assertions intact. Do not weaken production behavior to satisfy a fixture.
- Run antigravity_native managed and codex_native shared-children against the delivery of doco:delegation-target-contract. Only fixture logic and tests are in scope.

## Result
The Antigravity fixture verifies the original conversation, stream, binding and live child through both initial replay and an expired-cursor snapshot. The Codex simulator distinguishes the replacement prompt from the earlier parent in its handoff. Approval, endpoint retirement, ownership, schema and settlement checks remain in place.

Verification: `cargo test -p e-agent --test antigravity_native -- managed` and `cargo test -p e-agent --test codex_native -- shared-children` passed offline on Windows with the aligned delegation targets.
