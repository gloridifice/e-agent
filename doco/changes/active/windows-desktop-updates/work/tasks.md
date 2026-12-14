# Execution tasks

- [ ] 1.1 Build the Windows x64 bundle, portable data selection and per-user Setup locally.
  - Acceptance: Pass [distribution](specs/update.md#distribution) on a clean Windows account, including Unicode paths, uninstall, optional PATH and private storage checks.
- [ ] 1.2 Implement independent revision calculation, reproducible component reuse, signing and manual test-release builds.
  - Dependencies: 1.1
  - Acceptance: Demonstrate [revisions](specs/update.md#revisions), skipped releases and failed validation without publishing production assets.
- [ ] 2.1 Implement desktop discovery, download, verification and restart menus.
  - Dependencies: 1.2
  - Acceptance: Verify [button behavior](specs/update.md#button-and-restart-choice), offline retry, cancellation, theme, localization and persisted staging.
- [ ] 2.2 Implement service identity, restart lease, exclusive preparation and durable interruption checkpoints.
  - Dependencies: 1.2
  - Acceptance: Exercise [stop barriers](specs/update.md#stop-and-recover) including detached work, concurrent connections, unknown service identity and changed work counts.
- [ ] 2.3 Implement service recovery ledger, explicit paused-work controls and backend-specific continuation.
  - Dependencies: 2.2
  - Acceptance: Verify [recovery](specs/update.md#stop-and-recover) for each backend, including safe pause on unsupported cases and crash boundaries.
- [ ] 3.1 Integrate the independent updater, UI state handoff, health checks and rollback for both package types.
  - Dependencies: 2.1, 2.3
  - Acceptance: Pass [restart choices](specs/update.md#button-and-restart-choice) and [replacement failure](specs/update.md#replacement-failure), checking process identity and work continuity.
- [ ] 3.2 Extend stable release automation and synchronize delivered architecture, release guide and contracts.
  - Dependencies: 3.1
  - Acceptance: Draft validation rejects missing or inconsistent artifacts. Existing CLI packages remain available. Current documents describe verified behavior only.
- [ ] 3.3 Verify the complete upgrade matrix before authorizing stable distribution.
  - Dependencies: 3.2
  - Acceptance: Exercise all [scenarios](specs/update.md) with signed GitHub test releases on Windows x64. Record evidence, scoped Rust tests, workflow checks, workspace formatting, Clippy and Doco checks. Report unresolved cases; do not publish stable as part of testing.

## Verification

Windows environment isolation (1.1): locked release build and scoped Clippy passed with existing warnings. Running the Release CLI created private development SQLite storage and seeded configuration and seven themes without copying the desktop layout. Desktop created its own layout on exit. The production database timestamp remained unchanged. Development and flagged ZIP services held distinct listeners simultaneously; a duplicate listener on the same development root was rejected. The two test services were stopped manually because idle shutdown requires an earlier attachment. Hosted smoke checks now cover development isolation, seed-once behavior and shared Setup/unflagged ZIP defaults; hosted execution is pending.

Verification: 1.1 partial on the development Windows x64 host. Locked release build and binary check passed for `e-agent` and `e-desktop`. The [packager](../../../../../tools/windows/package.ps1) with `-SkipBuild` with Inno Setup 6.7.4 produced both local artifacts. In Unicode directories with spaces, portable `e history list` created private SQLite state, explicit state override won, an unsafe pre-created data directory was rejected, and both live and mock Desktop windows opened and saved settings. Setup installed and reinstalled, refused a locked service file (exit 7), then uninstalled leaving a user file and the original default PATH. A clean Windows account, optional PATH mutation, actual cross-version upgrades and full update rehearsal remain unverified. These three-binary local packages do not yet include the updater.

Verification: 1.2 and release automation in 3.2 partial. Ran the manual packaging command with separate locked builds, verified the four generated artifacts, and exercised both signature paths using disposable keys. Two Python release tests passed (revision and byte reuse with tamper rejection; exact-byte signature verification). `actionlint` 1.7.12 passed on all workflows, as did both Node generated-asset checks. The public submodule HEAD matched the gitlink. Hosted execution, protected signing credentials, signed prior-release reuse over GitHub, and draft download verification remain outstanding. No tag or release was created.
