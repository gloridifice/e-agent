<!-- doco:lifecycle v=1 created-at=2026-12-19T09:42:23Z completed-at=- archived-at=- -->
# macos-lan-support

## Purpose
Apple Silicon Desktop includes the Preview device capability but cannot open a live device directory, persist its LAN identity or serve workspaces. Support Mac users on either side of a connection without changing the Windows protocol or exposing a Release entry point.

## Scope and acceptance
The file-only storage decision in doco:macos-lan-file supersedes the original Keychain requirement. Use the [current device identity contract](../../../specs/configuration-and-storage.md#execution-host-bookmarks). The visiting client and execution host must present the same fingerprint after restart. Retain DPAPI on Windows, existing admission and consent, local-only sharing policy, and the shared production data environment. No migration, trust bypass, new protocol or public release.

Show the Projects globe in live macOS Debug and Preview; keep it out of Release. Build a verified local Preview DMG. Exercise discovery, pairing, mount, disconnect and reconnect between Windows and Mac in both directions with isolated state and real services. Require independent QA and distinguish live UI acceptance from driver and storage tests.

## Result
Pending — not completed.
