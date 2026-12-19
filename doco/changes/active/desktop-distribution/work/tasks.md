# Execution tasks

- [x] 1.1 Unify native packaging and channel identity.
  - Acceptance: Local Windows packages run with disabled updates; published variants and signed manifests distinguish platform and channel. Existing Windows reuse and signature checks pass.
- [x] 1.2 Wire both publication paths and preserve signing boundaries.
  - Dependencies: 1.1
  - Acceptance: Both platform jobs gate publication. Manual Preview cannot replace Stable. No dependency on commercial certificates by default.
- [ ] 2.1 Verify distribution and synchronize documentation.
  - Dependencies: 1.2
  - Acceptance: Run focused tests, native packaging, workflow lint and Doco checks; verify Windows hosted smoke and Apple builds before public rollout.

## Verification

Verification: Python 3.12 built local Windows x64 Preview and Release Setup and portable ZIPs. Both executables reported disabled channels and the expected capabilities. A local Preview publication rehearsal used the installed compiler instead of CI provisioning, a disposable signing key and no installer execution. The client, full, portable and Setup archives passed manifest checks; the extracted Preview reported the correct tag and used private portable storage. The Python verifier accepted the published v0.2.1 Ed25519 signature and full update ZIP from GitHub.

Verification: Five Python release tests passed, including cross-channel rejection, both platform manifests with fixture assets, tampering and stable component reuse. Actionlint 1.7.10, Ruff, workspace format, generated bridge asset and protocol checks passed. No release or remote workflow was triggered. Hosted installation, Apple Silicon packaging and certified signing remain unverified; require runner verification before rollout.
