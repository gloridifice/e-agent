# Execution tasks

- [ ] 1.1 Verify the selected library, transport binding and admission design against both native build targets before implementing the exchange.
  - Design: [implementation](implement.md)
  - Acceptance: Confirm the stable library API, license, dependency compatibility, channel binding, ownership of untrusted state and legacy behavior. Record the design check and stop on a material mismatch.
- [ ] 1.2 Implement the bounded one-time challenge and v5 first pairing in the runtime and host gateway.
  - Dependencies: 1.1
  - Acceptance: [Scenarios A–C](specs/pairing.md#acceptance-scenarios) pass at protocol level, including single-winner concurrency, rejection without access, pinned reconnect, version fencing and continuation.
- [ ] 2.1 Connect the fleet, visitor and host controls, including device details and expiration.
  - Dependencies: 1.2
  - Acceptance: [Scenarios A–C](specs/pairing.md#acceptance-scenarios) pass through the product flows and focused UI checks. No paste prerequisite or trust from discovery. No Release entry regression.
- [ ] 2.2 Exercise both native Preview roles on Windows and macOS.
  - Dependencies: 2.1
  - Acceptance: [Scenario D](specs/pairing.md#acceptance-scenarios) has redacted evidence for each direction and distinguishes real UI interactions from complementary tests. Record blockers rather than substituting mock results.
- [ ] 3.1 Review the integrated change and synchronize current contracts.
  - Dependencies: 2.2
  - Acceptance: Verify the [full target](specs/pairing.md), run formatting, Clippy, scoped regressions and Doco checks, and review final diffs, documentation, secret handling and evidence before completion. No other change lifecycle is affected.

## Verification

No execution checks have run yet. Record actual commands, platforms, results and any remaining limitations here.
