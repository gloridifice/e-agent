<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-08T07:05:36Z completed-at=2026-12-08T07:10:28Z archived-at=2026-12-21T07:30:12Z -->
# unify-eagent-environment

## Purpose
Legacy frontend names in environment variables make shared terminal controls look backend-specific and make adapter launch overrides hard to discover.

## Scope and acceptance
Use `EAGENT_` for the application's former DSHE, DSH_TUI, PIE and E-prefixed environment controls, including their cross-process producers, consumers, tooling and documentation. Keep the setting values, defaults, and launch isolation unchanged. Old settings are not aliases. Native provider, terminal, OS, and unrelated fixture variables, wire fields and stored data are out of scope. Verify that the renamed controls work, the generated contract is current, and bridge credentials do not pass through to children that should not receive them.

## Result
Renamed the application controls and synchronized their launch sites, companion, scripts and guides. Retired bridge variables are stripped rather than read as aliases. Native settings, wire payloads and persisted formats did not change.

Verification: exercised the new graphics, synchronized-output and timing switches in an isolated Windows ConPTY with the old switches also set. The Pi companion registered its managed bridge tools, cleared the bootstrap credentials and resolved a model alias through the new variable. The application build, scoped DSH launcher, workspace registration and transcript image tests, formatting and generated-artifact checks passed.
