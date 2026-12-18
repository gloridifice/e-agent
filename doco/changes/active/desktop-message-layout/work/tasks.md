# Execution tasks

- [x] 1.1 Classify and lay out transcript blocks in both lists.
  - Acceptance: Mixed work folds by boundaries, ephemeral progress stays visible, margins merge, stable owners survive regrouping.
- [x] 1.2 Share a frame clock and implement message indicators.
  - Acceptance: Working, retry and compaction preserve their distinct visuals and respect reduced motion and visible work.
- [x] 2.1 Verify the desktop and synchronize current contracts.
  - Dependencies: 1.1, 1.2
  - Acceptance: Scoped Rust checks, hidden fixtures, independent acceptance and Doco checks.

## Verification
With the shared Cargo target directory, `cargo test --locked -p e-desktop --bin e-desktop -- content:: live::transcript:: port::transcript:: ui::images::gallery:: grouped_history virtual_tool_tail scrollback_requests_history reply_images_ compact_keeps_visible_progress` passed (49 tests). `cargo fmt --all --check` and `git diff --check` passed. Workspace Clippy completed with warnings; `cargo clippy --locked --no-deps -p e-desktop --all-targets --message-format short` passed without warnings after cleanup.

Built `e-desktop` with `cargo build --locked -p e-desktop --bin e-desktop`. Hidden Windows fixture at 1280 × 1000, scale 1.25: compared ordinary and virtual layout, switched display modes, expanded and collapsed mixed work, observed the uncounted Responding tail, retry rotation and moving compaction corners. All final status replies stayed hidden with the original PID. Independent review verified the reduced-motion icons and identified two blockers and one refresh issue. The progress-anchor regression failed before the fix and passed afterward. Replaying the reviewer's hidden scenarios after fixes kept progress at the same pixel through Standard → Compact → Standard. All three reply buttons copied their own original Markdown into the hidden composer, including adjacent replies and a reply followed by thinking. Reduced-motion retry now schedules the next displayed second rather than continuously requesting frames; the live backoff cadence was not measured. Independent re-review on master passed: identical anchored text pixels across display mode switches, three correct Markdown clipboard results, static reduced-motion icons, both list paths, Preview and six focused tests. The reviewer checked countdown scheduling in source. All 49 scoped tests passed again on master after the parallel Pi changes landed.
