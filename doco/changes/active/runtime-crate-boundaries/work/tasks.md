# Execution tasks

- [ ] 1.1 Extract six production adapter crates, a common SDK and ACP implementation. Preserve the existing external application entry points and disable crates.io publication without disabling local or GitHub builds.
  - Design: [implementation](implement.md)
  - Acceptance: Move code with Git-detectable renames; isolate storage and usage via explicit inputs or shared independent utilities. Narrow exports; no per-frame boxing, service callbacks under locks or global plugin registry. Disable Cargo publishing and its release-only hooks for all workspace packages.

- [ ] 2.1 Verify integration and synchronize current documentation
  - Dependencies: 1.1
  - Acceptance: Verify isolated package checks, all six production dependency edges, packaged binary entry points, offline installability and existing release automation for binary packages.

## Verification
Pending implementation and integrated verification.
