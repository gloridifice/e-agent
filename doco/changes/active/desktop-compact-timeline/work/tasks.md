# Execution tasks

- [x] 1.1 Build the compact row plan and render the timeline.
  - Design: [Implementation](implement.md)
  - Acceptance: Independent steps preserve selection, markers, gallery layout, running state and Standard behavior.
- [x] 1.2 Project available local history durations.
  - Acceptance: Reliable measurements survive paging. Invalid and missing matches stay unknown without new stored data.
- [x] 2.1 Verify delivery and synchronize desktop contracts.
  - Dependencies: 1.1, 1.2
  - Acceptance: Run focused tests, hidden Desktop checks, formatting and Doco validation. Report limitations.

- [x] 3.1 Share the step markers and reasoning duration with Standard.
  - Acceptance: Toggle Standard icons without changing row layout, timing, selection or Compact markers. Verify the default, saved preference and live states in the native desktop.

- [x] 3.2 Share a subtle left-to-right text highlight across live activities.
  - Acceptance: Check tools and thinking in both modes, including expanded steps, mixed activity states, truncation, settlement and reduced motion.

- [x] 3.3 Distinguish command returns in both Desktop appearances.
  - Acceptance: Preserve the command marker through callback entry and success or failure. Keep agent arrows, running command behavior, log actions and row alignment.

## Verification
- The focused Desktop and conversation projector suites passed 16 and 23 tests respectively. The projector checked task identity without a log and restoration with a log. In hidden 2400 × 1600 GPUI fixtures, resumed a mixed batch in Standard Ferra and Compact Light with reduced motion. Checked queued and running markers, a frame in flight, log targets and green and red result badges against the standalone agent arrows. No protocol or storage changes were needed for the badge. Redacted history without task metadata retains the generic return arrow.
- The focused Desktop suite passed 13 tests, including sweep direction and loop boundaries. In 2400 × 1600 hidden GPUI fixtures, compared frames of Standard and Compact tools and reasoning, expanded parallel calls, checked ellipsis and grouped reads, and stopped running work. Settled text stayed still. Reduced motion kept the label pixels identical while time advanced. Checked Ferra with icons and Light with the Standard icons disabled.
- Standard icons passed the saved preference round trip and 11 other focused Desktop tests. In a 2400 × 1600 hidden GPUI fixture, toggling icons preserved text alignment, grouped file targets and live reasoning time. Compact retained its markers, returning to Standard restored dots, and restarting preserved the disabled choice. After re-enabling icons, stopping the simulated reasoning stream removed its badge and froze the time.
- Reasoning uses the same live and finished clock as tools. Checked 22 projector tests and 13 focused Desktop tests with `cargo test --locked -p e-client --lib conversation::project::tests::` and the scoped Desktop suite. In a hidden 2400 × 1600 fixture, expanded two consecutive thoughts, stopped the live one and confirmed the total and both individual durations stayed fixed. The untimed history row remained blank.
- The lower-right busy badge was checked on expanded, hovered and selected steps with parallel tool calls in hidden 2400 × 1600 Ferra and Light fixtures. The 22 conversation projection tests and 11 focused Desktop tests passed, including live reasoning, replay, completion, suffix delivery and tool handoff.
- Desktop build passed with `cargo build --locked -p e-desktop --bin e-desktop`. Dev and test profile debug information was disabled in the shell.
- The scoped Desktop test invocation passed 15 tests covering rows, summaries, live transcript projection, galleries, progress and history anchors. The storage test `cargo test --locked -p e-agent-store --lib usage_stats::timing` passed the completion-order and ambiguity checks.
- Compared the offline reader at both ends of each sample run with all 52 and 59 expected individual durations. Both matched without writing to the history store.
- Exercised hidden Windows fixtures at 2400 × 1600 and 1210 × 970. Opened and closed steps, selected an inner call and retained Preview, checked the long virtual list, parallel clocks with reduced motion, image disclosure and zoom, Chinese Ferra and English Light. Verified hidden child status and shutdown. Provider execution and a remote host were outside fixture acceptance.
- Workspace formatting, Clippy for default targets and all affected packages, and Git whitespace checks passed. Clippy still reports unrelated warnings. Updated the presentation, style, architecture and local usage contracts.
