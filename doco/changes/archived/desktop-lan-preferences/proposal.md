<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-20T11:39:34Z completed-at=2026-12-21T08:16:16Z archived-at=2026-12-21T08:16:22Z -->
# desktop-lan-preferences

## Purpose
Share this PC forgets the host's choice when Desktop exits. Remember a successful opt-in without leaving the service open after Desktop disconnects.

## Scope and acceptance
Store the enabled preference, private IPv4 address, UDP port and display name in live Desktop state. In LAN-capable builds, restore sharing once on startup after loading local projects. Use only the saved endpoint; on failure leave sharing off and direct the user to check it. A manual stop must survive restart and keep the fields editable. Old layouts default to off. Fixtures and Stable must never start sharing from this preference. Verify startup, status changes and saved state at the desktop command boundary. Do not persist pairing material or change service lifetime, trust or project eligibility.

## Result
Desktop now persists confirmed LAN sharing settings and restores the saved endpoint on startup where the device feature is available. Manual stop preserves the editable fields and disables restoration; demo and Stable startup do not start sharing.

Verification: `cargo test --locked -p e-desktop --bin e-desktop -- lan_sharing_survives_restart_and_stop_preserves_fields --test-threads=1` passed in the scoped Desktop run. The GPUI test checks invalid and demo startup, one saved-endpoint start, stop and restart, and requiring a listening confirmation before persistence. It uses disposable state and command events, not a real LAN session. Workspace formatting passed.
