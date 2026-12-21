<!-- doco:lifecycle v=1 created-at=2026-12-19T09:42:55Z completed-at=2026-12-21T08:39:48Z archived-at=2026-12-21T08:39:53Z -->
# desktop-distribution

## Purpose
Ship Preview and Stable for both supported desktop platforms without requiring commercial certificates. Keep locally packaged daily builds outside managed updates.

## Scope and acceptance
Use one Python packaging CLI for Windows x64 and Apple Silicon. Preserve local packaging, storage selection, stable revision reuse and optional Developer ID notarization. Publish signed platform manifests with distinct channel keys. Manual Preview from dev/main must create a unique prerelease, never Latest; stable tags must still publish CLI archives. Verify build identity, digests and installation behavior. Disclose unsigned Windows and ad hoc Mac limitations. No updater client, public release or storage migration in this change.

## Result
Delivered Windows distribution and publication paths with channel separation and desktop download links. Local Windows packaging and simulated publication passed. Hosted installation, Apple Silicon packaging and certified signing remain unverified; the owner accepted archival with these limitations, which remain relevant before rollout.

## Verification
Recorded release tests, local Windows Preview and Release packaging, simulated uploads with disposable signing keys, manifest checks and workflow lint passed. No release or remote workflow was triggered.
