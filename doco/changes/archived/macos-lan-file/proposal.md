<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-20T03:52:06Z completed-at=2026-12-20T03:58:08Z archived-at=2026-12-21T07:27:52Z -->
# macos-lan-file

## Purpose
Avoid LAN Keychain prompts on macOS, including after Preview updates.

## Scope and acceptance
Use only owner-private unencrypted files in the service state root. Verify concurrent first use, stable reopen, ignored legacy references and rejection of damaged or unsafe files on Apple Silicon. Remove selection commands and Keychain guidance. No migration: Keychain-only peers must pair again. Preserve Windows DPAPI, LAN protocol and dictation credentials.

## Result
macOS LAN now uses only the private state directory, without Keychain access or migration. Keychain-only installations must pair again.

Verification: Apple Silicon runtime and server builds and Desktop Preview check passed. Both native storage tests passed, covering concurrent creation, ignored legacy references, stable reopen, root isolation and unsafe or damaged files. Server help no longer advertises selection commands. The Windows two-service LAN regression and workspace formatting passed. No physical LAN or installed-app test was performed.
