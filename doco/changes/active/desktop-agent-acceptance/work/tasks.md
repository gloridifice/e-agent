# Execution tasks

- [x] 1.1 Build the supervisor skill and discovery/plan CLI described in [the design](implement.md#3-apis-and-data-model).
  - Acceptance: Enumerate all installed, disabled and missing adapters without inference. Show actionable setup gaps. Reject stale, ambiguous, unpriced or unapproved choices, including child routes, unless the specific exception is authorized. Preview the matrix and limits without sending.
- [x] 1.2 Deliver the isolated Windows integration launcher and read-only observations.
  - Acceptance: Exercise a real GPUI window with a disposable service and offline peer. Keep ordinary hidden live startup rejected. Verify isolation, input, screenshot dimensions, EOF, timeout and process cleanup.
- [x] 2.1 Implement the scenario engine and audit artifacts.
  - Dependencies: 1.1, 1.2
  - Acceptance: Run two offline routes through both kinds of switch. Detect a wrong answer and a failed handoff. Inspect a labeled composite, verify no loose frames remain and review a partial failure after shutdown.
- [x] 2.2 Extend the capability matrix and enforce hosted execution limits.
  - Dependencies: 2.1
  - Acceptance: Exercise supported tool, delegation, history, independent session, command and recovery scenarios from [the scenario table](implement.md#4-algorithms-and-rules). Prove rejection before launch for out-of-plan models, commands and exhausted limits. Distinguish unsupported, blocked and failed coverage.
- [ ] 3.1 Validate the end-to-end workflow and publish the delivered contracts.
  - Dependencies: 2.2
  - Acceptance: Verify deterministic regression cases, then separately authorized low-cost live handoff and supported task paths. Review composites as the supervisor. Record uncovered combinations, update the testing guide, architecture and interaction contract, and run scoped validation.

## Verification
- Windows: both fixtures and 26 offline cases passed with installed Pi and Codex CLIs using synthetic loopback responses. Reviewed all composites. Two short commands settled before the running-state capture; corrected the captions and verified both reruns. Forced wrong-answer, capture failure and deadline checks failed as intended. The deadline check uncovered an orphaned temporary frame; the runner now owns its location and the repeat left no case directory or frame.
- Checked explicit approval, model selection, launch limits, refusal of unplanned work, normal hidden startup rejection, service architecture, formatting and Clippy. Scoped native fixture tests covered Pi callback pause/resume, receipts and lost replies, Codex handoff failure and child ownership, and Cursor trust races. These are service-level checks, not Desktop screenshots of those recovery paths.
- Three additional Desktop cases passed: Pi exits while a synthetic write awaits permission and the review is withdrawn without a write; interruption holds a completed command until the next send; a Pi child completing after a Codex handoff does not wake the replacement binding. The offline peers do not emulate every adapter or every native tool. Retry and receipt ordering remain service-level checks.
- DSH ACP cutover on Windows: 22 hidden Desktop cases passed with installed DSH, Pi and Codex CLIs against loopback; no failures or blocked cases. Reviewed all composites for continuity, Preview, approval, queue, interruption and recovery, and child results. `history-dsh` is unsupported at the model level; the chat case verifies saved transcript reopen. Antigravity, Claude and Cursor were outside this loopback matrix.
- 3.1 remains open. Discovery found six installed adapters, five with model candidates and DSH with native default only. No paid or subscription inference was authorized or run. All hosted routes and combinations remain unverified.
