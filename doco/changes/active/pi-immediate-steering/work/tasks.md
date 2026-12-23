# Delivery and verification

- [x] 1.1 Implement immediate steering, scoped withdrawal and main interruption.
  - Acceptance: Service tests cover stale confirmation, consumption and interruption while withdrawal is pending.
  - Verification: `cargo test -p e-agent --test pi_shared -- steering` and the `queue` and `interrupt` modes passed, as did `cargo test -p e-agent --test codex_native -- shared-steering`. A Node companion smoke check exercised enqueue, redaction, preserved unrelated context and the consumption-first race. These are fixture results, not hosted acceptance.
- [x] 1.2 Implement Desktop queue actions and synchronize current contracts.
  - Acceptance: Desktop compiles and current docs distinguish Esc, row withdrawal and main interruption.
  - Verification: `cargo test -p e-desktop native_commands_use_the_advertising_pi_binding_and_acknowledge_only_on_reply` passed, including Esc with a non-withdrawable head and a stop sent before the withdrawal reply. `cargo clippy -p e-desktop -p e-agent --all-targets` passed with warnings.
- [ ] 2.1 Verify live Desktop acceptance separately.
  - Acceptance: Check cancellation, stale confirmation and independent tasks using real Desktop interactions.
