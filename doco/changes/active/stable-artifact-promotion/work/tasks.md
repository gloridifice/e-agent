# Tasks

- [x] 1.1 Separate cache warming and candidate builds from publication.
  - Acceptance: Read-only warm jobs compile independently without qualification gates; failed jobs retain usable caches. Release validation still fails on test errors.
  - Verification: actionlint and nested workflow permission checks passed. The offline `cargo test --locked --no-run` invocation compiled both fixtures on Windows. The local Windows warm path also compiled speech helpers, server and clients.
- [x] 1.2 Implement candidate sealing, preflight and promotion.
  - Acceptance: Stable uses exactly the eligible rehearsal assets and no branch signing; wrong sources, expired or altered artifacts, changed keys and stale baselines block promotion. Preserve Preview and Developer ID routing.
  - Verification: The distribution suite exercised rehearsal sealing, transfer, signing and verification with disposable keys and rejected changed inputs. The candidate workspace check passed; the same branch failed both signing-source and Stable source checks as required.
- [ ] 2.1 Update release guidance and verify the workflow.
  - Dependencies: 1.1, 1.2
  - Acceptance: Distribution tests, workflow checks and Doco checks pass. Confirm hosted rehearsal and promotion on an authorized release.
  - Verification: Distribution unittest discovery passed (17 passed; dpkg and rpm skipped on Windows). Downloaded and verified the Windows CLI archive from GitHub run 53123041206; the old workflow was correctly ineligible for promotion. `doco check stable-artifact-promotion` passed. Hosted runs remain pending.
