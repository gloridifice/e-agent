# Execution tasks

- [x] 1.1 Implement batch publication and watch ledger lifecycle.
  Acceptance: exact batch, independent quotas, no target effects, bounded cancellation and restart invalidation.
- [x] 1.2 Expose the tools and enforce scope, delivery and Bot boundaries.
  Dependencies: 1.1
  Acceptance: authorized bridges only, one metadata callback, pause, discard, no replay and no command grant.
- [x] 2.1 Integrate both task surfaces and Bot privacy and motion.
  Dependencies: 1.2
  Acceptance: target title, elapsed time, separate cancel and Desktop navigation, ordinary history, no Bot plumbing.
- [x] 3.1 Synchronize current contracts and verify end to end.
  Dependencies: 2.1
  Acceptance: scoped regressions, isolated workflow evidence, formatting, Clippy, Doco and explicit limitations.

## Verification

Verification: isolated on Windows, starting at `49837b18`.

- `cargo test --locked -p e-agent --test codex_native -- session-watch` passed with native protocol fixtures. Ordinary and Bot observers of one failed queue received distinct results and read history through the terminal watermark. Covered Pi Bot wake-up, owner isolation, invalid purposes, private and out-of-project targets, duplicate admission, passive waits, cancellation, Stop All, pause/resume across a later target turn, confirmed user interruption, completion racing a stop, lost worker and silent return display.
- Both `node --test` cases in [pi_observation.test.mjs](../../../../../crates/e-server/tests/pi_observation.test.mjs) passed. Scoped Rust checks passed for session observation, storage quotas and restart expiry, callback reservation, visitor projection, client correlation and both frontend callback layouts.
- Two terminal clients running the installed Pi CLI with an isolated loopback model passed idle and active-turn delivery. The latter kept the same run ID across the callback. Cancelled and re-registered in TUI. Held a target command callback and, separately, a delegated Pi child callback open and confirmed no early return. Checked the delivered watermark and rejection of a command from the watch callback.
- The `workspace-bot`, `workspace-bot-pi`, `shared-steering` and `callback-delegation` modes of `codex_native` passed. The debug e-agent and e-desktop binaries built together.
- Hidden Desktop fixture: inspected the wait timer, return marker, silent notice, title click into a read-only target, cancellation without stopping the target, and Bot chat and sidebar indicators without tool, watch or return details.
- `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets` (warnings), `git diff --check` and `doco check session-watch` passed. Current architecture and four affected contracts updated. Keep this change active for review.

Limits: no hosted inference or live LAN test. Native MCP and Bot scenarios used protocol fixtures; desktop visual checks used hidden fixture windows. Restart recovery was checked at the ledger boundary. No separate end-to-end run for a pending child approval or every eligible MCP backend.
