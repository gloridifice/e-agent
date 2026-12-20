# Implementation design

## 1. Baseline and goals

At 6d578f0 Windows uses PowerShell and Node signing, macOS uses Python and Bash with opt-in certified publication. No overlapping edits in this worktree. Keep the existing Windows updater effort separate.

## 2. Overall approach

The Python entry point selects a native adapter. Shared modules own version, channel, Cargo and speech builds, hashing and Ed25519 via cryptography.

## 3. APIs and data model

Use local release/preview/debug variants with disabled channels. Reserve published identities for validated Actions tag or dev/main dispatch contexts. Preserve stable component reuse and signed schema 1, bind Preview to its own tag and monotonically ordered build, and sign separate Mac metadata.

## 4. Algorithms and rules

Never run uploaded code in signing jobs. Keep Apple signing phases isolated and fail closed on missing credentials. Reuse one workflow for both channels, serialize each channel, stage drafts and verify downloaded assets before publication. A release branch exercises the build matrix and signed-baseline Windows upgrade without access to production signing or publication.

## 5. Fixed decisions and discretion

No automated deployment as part of development. Use native platform tools, not shell packagers. Keep storage independent of channel. Stable excludes LAN; Preview and Debug pair the active device driver with a LAN-enabled service.

## 6. Verification and documentation impact

Verify CLI and channel failures, Windows packages, existing signature interoperability, workflow syntax and native runner checks. Update current architecture and build guides. Hosted and Apple checks require matching environments.
