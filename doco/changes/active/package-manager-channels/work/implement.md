# Implementation design

## 1. Baseline and goals
At 15a273cb the checkout was clean. tools/distribution/publish.py verifies the GitHub release and writes SHA256SUMS. v0.5.0 provides root-level CLI pairs, the Inno per-user installer and the Apple Silicon DMG. No registry publication exists for these packages.

## 2. Overall approach
Keep release publication independent. A small Python reader checks the live stable release against its checksums. Deploy it with repository-local automation to the public bucket and tap; their own scheduled and manually triggered jobs need no cross-repository write token. WinGet uses a versioned, reviewable upstream PR. mise reads the existing assets directly.

## 3. APIs and data model
The release selector accepts only a stable vX.Y.Z latest tag and unique, versioned asset names with matching GitHub and SHA256SUMS digests. The package repositories own their manifests; do not load remote code during refresh. Render WinGet version, installer and default locale files under the upstream package path. Submit only that version from a fork.

## 4. Algorithms and rules
Reject downgrade or same-version digest replacement. Validate before pushing. Serialize refresh in each downstream repository and use normal non-force pushes. Keep Cask and Setup from claiming CLI names automatically. CLI archives preserve adjacent e and e-server. Native Desktop update and service checks remain unchanged.

## 5. Fixed decisions and discretion
Only stable Windows x64, Linux x64 GNU and macOS Apple Silicon as applicable. No unsigned update bypass, external CLA acceptance, system policy change or local Desktop replacement. No mise short name until accepted by its registry. Blocked: none.

## 6. Verification and documentation impact
Check the current release, malformed data and replay behavior. Exercise isolated installs, both CLI help commands, WinGet validation and native Homebrew checks where available. Document channel commands, maintenance and pending approvals in the development guide. No runtime or data-format changes.
