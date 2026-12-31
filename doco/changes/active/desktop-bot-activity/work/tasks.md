# Delivery plan

- [ ] 1.1 Project the [parent evidence](implement.md#apis-and-data-model) at the live driver boundary and supply fixture equivalents.
  Acceptance: Live tool start/end, streaming, settlement and recovery update even when ordinary Status stays unchanged. Queue-only, history, reconnect and stale keys cannot fabricate work. Parent failure remains visible with active tasks. Verify observer decisions, cold start without a subscription and disconnect as error rather than decision. Input behavior is unchanged.
- [ ] 1.2 Aggregate current assignments and live child rows by [identity and priority](implement.md#algorithms-and-rules).
  Dependencies: 1.1
  Acceptance: Mixed blocked, failed, working, listening and background cases produce disjoint counts and ordered hover data. Exercise hidden, superseded and manually resumed targets, duplicate IDs, paused delivery, cancellation, finished returns alongside a new watch on the same target, disconnected target fallback, terminal undelivered failures and a subsequent unrelated turn. Use fixtures for non-watch child jobs; the /btw command alone leaves the badge blank.
- [ ] 2.1 Replace the rotating badge and emoji on [both surfaces](implement.md#fixed-decisions-and-discretion).
  Dependencies: 1.2
  Acceptance: In a fixture with two working assignments, one watch and one job, show spinner 2; foreground tool use switches to Wrench; a blocked target overrides only the sidebar. Clearing each category reveals the next immediately. Hover includes suppressed categories. No check or tail spacing when only unread. Check narrow rows with double-digit counts, passive watch mood, tab and floating avatar, and the separate avatar tooltip. Avatar counts, navigation and Status rows remain intact.
- [ ] 2.2 Verify the delivered behavior and synchronize current Desktop presentation rules.
  Dependencies: 2.1
  Acceptance: Run scoped projection and Desktop regression checks, then exercise a real local Bot with assignment and watch transitions. Inspect sidebar, hover and tail in both languages, normal and reduced motion, including a steady count past the former 13-second cycle. Confirm no incorrect flash on reconnect or callback, no change to ordinary sessions, and run `doco check desktop-bot-activity`. Record evidence and any unverified cases.
