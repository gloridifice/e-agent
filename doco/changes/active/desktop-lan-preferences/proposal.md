<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-20T11:39:34Z completed-at=- archived-at=- -->
# desktop-lan-preferences

## Purpose
Share this PC forgets the host's choice when Desktop exits. Remember a successful opt-in without leaving the service open after Desktop disconnects.

## Scope and acceptance
Store the enabled preference, private IPv4 address, UDP port and display name in live Desktop state. In LAN-capable builds, restore sharing once on startup after loading local projects. Use only the saved endpoint; on failure leave sharing off and direct the user to check it. A manual stop must survive restart and keep the fields editable. Old layouts default to off. Fixtures and Stable must never start sharing from this preference. Verify startup, status changes and saved state at the desktop command boundary. Do not persist pairing material or change service lifetime, trust or project eligibility.

## Result
Pending — not completed.
