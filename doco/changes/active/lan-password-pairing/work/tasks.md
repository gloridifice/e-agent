# Execution tasks

- [x] 1.1 Verify the selected library, transport binding and admission design against both native build targets before implementing the exchange.
  - Design: [implementation](implement.md)
  - Acceptance: Confirm the stable library API, license, dependency compatibility, channel binding, ownership of untrusted state and legacy behavior. Record the design check and stop on a material mismatch.
- [x] 1.2 Implement the bounded one-time challenge and v5 first pairing in the runtime and host gateway.
  - Dependencies: 1.1
  - Acceptance: [Scenarios A–C](specs/pairing.md#acceptance-scenarios) pass at protocol level, including single-winner concurrency, rejection without access, pinned reconnect, version fencing and continuation.
- [x] 2.1 Connect the fleet, visitor and host controls, including device details and expiration.
  - Dependencies: 1.2
  - Acceptance: [Scenarios A–C](specs/pairing.md#acceptance-scenarios) pass through the product flows and focused UI checks. No paste prerequisite or trust from discovery. No Release entry regression.
- [ ] 2.2 Exercise both native Preview roles on Windows and macOS.
  - Dependencies: 2.1
  - Acceptance: [Scenario D](specs/pairing.md#acceptance-scenarios) has redacted evidence for each direction and distinguishes real UI interactions from complementary tests. Record blockers rather than substituting mock results.
  - Blocked: No operator ran the two signed-in desktop sessions or handled host approval and any OS/Keychain prompts. Neither physical direction nor same-root protected Mac identity across both roles has been accepted.
- [ ] 3.1 Review the integrated change and synchronize current contracts.
  - Dependencies: 2.2
  - Acceptance: Verify the [full target](specs/pairing.md), run formatting, Clippy, scoped regressions and Doco checks, and review final diffs, documentation, secret handling and evidence before completion. No other change lifecycle is affected.
  - Blocked: Awaiting scenario D; delivered contracts are already synchronized in current Doco.

## Verification

- Design gate: Windows x64 MSVC and Apple Silicon macOS, rustc 1.99.1: `cargo check --locked -p e-runtime --features lan` passed on each with the selected dependencies. `opaque-ke` 4.0.1 is MIT/Apache-2.0, requires Rust 1.85, and ships the selected Ristretto255/TripleDh/SHA-512 and Argon2 APIs. It pins `generic-array` 0.14.7; both native graphs resolve. Its login context API accepts the Quinn TLS exporter and the ordered proved pins. Pairing returns the public code mode before the client library constructs its credential request, which already takes the password. This is a framed prelude on the same stream, not a second authentication attempt. The pinned verifier remains a separate path; the admission ALPN and framed version fence the legacy exchange before authority.
- Windows x64: `cargo test --locked --release -p e-runtime --features lan --lib lan::` passed 15 tests, including DPAPI, link recovery, TLS policy, bounded frames and single-use pairing. The scoped Windows `fleet::tests` and `shared_session::gateway::tests` passed (1 and 3 tests), exercising mounted workspace reconciliation, presence, continuation and revocation. These are loopback tests.
- Apple Silicon macOS: `cargo test --locked -p e-runtime --features lan --lib lan::admission` (10) and `--lib lan::tests` (4) passed. These exercised disposable in-memory keys, not login Keychain access.
- Both physical machines built the optimized Preview client and sibling service. The retained binaries identify as Windows x64 PE and macOS arm64 Mach-O; both report Preview with the device entry and updates disabled. All five `local_ipc::tests` passed from the scoped runtime test binaries on each platform, including version mismatch.
- Windows Desktop: `cargo test --locked --release -p e-desktop --bin e-desktop --features preview live::tests::lan` passed the live-driver loopback test for password-only pairing, workspace mounting and history across takeover and restart. The two opt-in tests requiring a native Claude executable were not run. `live_projects_device_entry_starts_discovery_only_in_enabled_builds` passed with Preview enabled and with standard Release features.
- Windows native hidden Preview fixture: inspected both visitor routes, remember control, connected state, and the host transition from sharing without an invitation to a grouped synthetic code and decreasing countdown. Pasting into the fixture's private address field verified the copy omitted the separator and kept leading zeroes. No live service or network was used.
- `cargo fmt --all --check`, `git diff --check` and `doco check lan-password-pairing` passed; Doco reports the unfinished tasks and blockers. Windows `cargo clippy --locked --release --workspace --all-targets` with Desktop Preview enabled passed with warnings outside the changed files.
- The external Windows and Mac QA artifact directories contain the operator checklist, isolated launch scripts, logs and build manifests. Do not record live secrets. Physical Windows-host/Mac-visitor and Mac-host/Windows-visitor are both unrun.
