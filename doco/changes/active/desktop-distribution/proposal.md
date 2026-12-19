<!-- doco:lifecycle v=1 created-at=2026-12-19T09:42:55Z completed-at=- archived-at=- -->
# desktop-distribution

## Purpose
Ship Preview and Stable for both supported desktop platforms without requiring commercial certificates. Keep locally packaged daily builds outside managed updates.

## Scope and acceptance
Use one Python packaging CLI for Windows x64 and Apple Silicon. Preserve local packaging, storage selection, stable revision reuse and optional Developer ID notarization. Publish signed platform manifests with distinct channel keys. Manual Preview from dev/main must create a unique prerelease, never Latest; stable tags must still publish CLI archives. Verify build identity, digests and installation behavior. Disclose unsigned Windows and ad hoc Mac limitations. No updater client, public release or storage migration in this change.

## Result
Pending — not completed.
