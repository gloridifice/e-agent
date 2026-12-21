<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-19T12:55:34Z completed-at=2026-12-19T13:07:58Z archived-at=2026-12-21T07:25:23Z -->
# Preview device management in the native desktop demo

## Purpose
Design review needs a populated Devices page without pairing real hardware. The existing mock discovers peers only after opening Connect and starts with no saved hosts or project choices.

## Scope and acceptance
Use the native desktop demo driver and the real device dialog. Show connected and offline remembered hosts, project choices with both attached and available states, and a discoverable nearby host. Refine the management layout in the review worktree to distinguish device identity, status, projects and secondary actions. Keep fingerprints accessible without dominating the view. Use the same controls for the demo and live projection; do not change the live driver. Support local-only interactions for reviewing the states, including changing pages, refreshing nearby devices, expanding hosts, disconnecting, reconnecting and attaching or removing a project. Keep mock data synthetic and in memory. Do not change live connections, persisted user data, unrelated fixtures or the website. Verify both pages and representative controls in Windows hidden mode, then open the populated native demo for review. Document how to reach it.

## Result
Debug and Preview now populate the native mock with remembered hosts, a visitor and projects. The dedicated devices fixture opens Devices directly. Host rows group connection state and actions with indented project choices. Show fingerprints reveals full device identities. No live driver or saved-state format changed.

Verification: the locked Windows debug build passed. At 2400 × 1600, hidden native clicks opened Devices from the mock globe and exercised collapse, project addition/removal, disconnect, reconnect, fingerprints, Connect, refresh and selecting a discovered host. The fixture also rendered at 1120 × 920. Both hidden clients stayed hidden; a separate visible demo opened for review. Workspace formatting and diff checks passed.
