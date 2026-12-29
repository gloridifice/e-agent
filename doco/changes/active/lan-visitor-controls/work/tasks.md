# Execution tasks

- [x] 1.1 Implement host visitor policy and local management.
  - Design: [implementation](implement.md)
  - Acceptance: Reject blocked pins across restart and all inbound routes. Remove trust and links. Unblocking requires new pairing.
- [x] 1.2 Deliver request modal, inactive notification and visitor management.
  - Dependencies: 1.1
  - Acceptance: Check separate action groups, block confirmation and cancellation, explicit decisions, Escape, backdrop, request lifetime, visitor controls, dots and the blocklist in the offline desktop.
- [x] 2.1 Verify and synchronize delivered contracts.
  - Dependencies: 1.1, 1.2
  - Acceptance: Run scoped regressions, Rust and Doco checks. Record evidence and limitations.

## Verification
- Windows, isolated state and loopback only: scoped `cargo test --locked -p e-runtime --features lan --lib` filters for local IPC, request blocking, remembered pins, concurrent pairing, host departure and consent cancellation passed (12 tests). The blocked device could not spend invitation attempts; a different device could still pair. Restart retained the block; unblocking required another pairing.
- `cargo test --locked -p e-server --features lan --lib shared_session::gateway::tests::management_revokes_or_blocks` passed for live and recoverable links. Verified local management status, disconnect, rejected return, unblock without trust and ordinary revocation.
- `cargo test --locked -p e-client --features lan --lib fleet::tests::recovery::proxy_rejects_changed_host_identity` passed with a disposable host and visitor on loopback.
- Windows hidden fixtures at 125% display scale showed the separate modal over Devices and the workspace. At 760 × 680 with English text at 200%, Page Down revealed the full warning after expanding the fingerprint. Blocking the temporary connected visitor and a remembered offline visitor added both to Blocklist. Removing both left the visitor list empty and the remote hosts unchanged.
- At 1606 × 916 in the Chinese `manage` fixture, Deny and block aligned with the left edge of the device card. Ignore and Allow aligned with the right edge. The first click kept the request open and showed the device and consequences. Enter and backdrop clicks did not confirm. Both Cancel and Escape returned to the original request, where Ignore declined it without adding a block. Confirming instead added exactly that device to Blocklist. Tab and Enter on Allow admitted the temporary visitor. Non-expandable rows showed muted dots instead of arrows. In the `request` fixture, opening confirmation after 50 seconds did not extend the 60-second deadline: the dialog disappeared by the next capture at 62 seconds.
- `cargo fmt --all --check` and locked all-target Clippy checks for e-desktop, e-native-ui, e-runtime, e-client and e-server with LAN support passed. Warnings were outside the edited files. The additional runtime filters `failed_block_write canceled_or_timed_out_consent blocked_request_survives_restart` passed: a failed write denied the request without publishing a block, and expired or canceled requests could not be used to block a visitor.
- Seven desktop tests passed with `cargo test --locked -p e-desktop --bin e-desktop -- ui::devices:: desktop_keyboard_ownership_and_live_editing live_projects_device_entry_starts_discovery_only_in_enabled_builds visitor_review_`. Enter and Space did not authorize a visitor. Held Escape left confirmation without declining the request. Only explicit confirmation sent a block, once, for the current request. GPUI's test platform recorded one informational notification for an inactive window, no activation, dismissal when the request ended and no notification in the foreground. Actual OS delivery and permissions were not tested.
- Updated the interaction, runtime and storage contracts and the offline fixture guide. Both `doco check lan-visitor-controls` and `doco check desktop-settings-page` passed, as did `git diff --check`. No live LAN sharing or external devices were used.
