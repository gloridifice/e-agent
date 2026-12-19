# Execution tasks

- [x] 1.1 Add protected Mac identity storage
  - Design: [implementation](implement.md)
  - Acceptance: Concurrent opens and restart converge, separate roots differ, a broken reference or unavailable key fails without replacement and no private key is written to state.
- [ ] 1.2 Enable the Mac gateway, visitor and device UI
  - Dependencies: 1.1
  - Acceptance: Both roles work with the existing admission rules; eligible local workspace checks are enforced. Only Debug and Preview have the entry.
- [ ] 1.3 Package and document macOS Preview
  - Dependencies: 1.2
  - Acceptance: Verify mounted DMG identity, signatures and helpers; Release remains distinct. Synchronize current documents.
- [ ] 2.1 Verify integration and obtain independent QA
  - Dependencies: 1.3
  - Acceptance: Confirm Windows and macOS Preview in both roles, pairing, discovery, mount, disconnect, stable identity and reconnect. Record native UI and driver evidence separately. Check formatting, scoped regressions and Doco.

## Verification
- Verification: Native macOS 14.7.4 arm64, locked Cargo tests: 16 runtime LAN and local IPC tests passed, including concurrent first use in a disposable Keychain, repeat access, root separation, deleted item, malformed reference and symlink rejection. This does not prove consent across two signed executables.
- Verification: 12 Mac server tests (host catalog, remote resources and remote session control), 4 directory tests and 4 GPUI remote tests passed. The remote fixture now creates the project below the physical temporary parent and compares upload containment against the actual store root. No project symlink check was relaxed. A simulated click with demo mode off failed on the old Windows-only gate and opened device management and requested discovery with the new gate.
- Verification: Windows Preview binary check and 15 focused tests passed (DPAPI, fleet, gateway, uploads, control and GPUI). Both systems passed workspace formatting.
- Verification: Independent read-only QA requested a rerun of the previously failing server suite and proof of two-process Keychain access. On the integrated `1d0886e` base, `cargo test --locked -p e-server --features lan --lib -- host_catalog:: remote_resources:: shared_session::remote::tests --test-threads=1` passed all 12 again. The four GPUI remote tests also passed. The device click test passed in Debug and both optimized variants: Preview dispatched discovery and Release did not.
- Verification: The unified native packager built local macOS Preview and Release. Both mounted images and extracted CLI pairs passed checks for signatures, helper pins, microphone metadata and variant identity. The Preview app uses its own bundle identifier. The Windows build produced Preview Setup and a portable ZIP; the client identity and all archived files matched. No installer was run.
- Verification: With a tunnel owning the default route on both computers, a temporary GPUI check clicked the Projects globe, switched to Share and toggled hosting without typing. Before the fix neither desktop dispatched Start. Afterward each dispatched Start with its own Wi-Fi address and port 8443, not the tunnel or WSL address. This used native interface enumeration and a captured command channel, not live hosting.
- Blocked: SSH has a locked default Keychain and no desktop accessibility authorization. Native two-process login Keychain approval and two-device Preview interaction still require the signed-in desktop user. No previous protocol-only run counts as that acceptance. No approved non-local volume was available for a physical mount check. Independent QA has not signed off.
