# Execution tasks

- [x] 1.1 Reproduce the scroll failure at frame boundaries
  - Acceptance: Separate long prose re-entry, nested table re-entry and wheel input during a cold parse.
- [x] 1.2 Stabilize reply layout and Bot row planning
  - Dependencies: 1.1
  - Design: [implementation](implement.md)
  - Acceptance: Retain bounded Markdown state, preserve reading position and exclude hidden rows from virtual geometry.
- [x] 2.1 Verify Desktop scrolling and review current documents
  - Dependencies: 1.2
  - Acceptance: Check immediate frames, history, resize, tail and ordinary folding. Compare isolated hidden fixtures when available.

## Verification

Baseline: `cargo test --locked -p e-desktop --bin e-desktop -- scrollback_reentry scrollback_into_a_cold --test-threads=1` failed. On first return the range dropped from 21350 to 2451 px for prose and from 5412 to 2324 px for a nested table. A 390 px cold wheel burst put the next row at y=7025 instead of y=477. Reuse alone passed the warm case but still failed the cold burst. With only reuse and deferred input, hiding the transcript for a frame dropped the known range from 9099 to 2211 px on return. The late Bot catalog also left 51 virtual entries for 41 bubbles and a footer.

Verification: `cargo test --locked -p e-desktop --bin e-desktop -- scrollback grouped_history compact_keeps virtual_tool_tail workspace_bot paging_ gallery_ content::rows:: quote_selected desktop_keyboard_ownership_and_live_editing --test-threads=1` passed 31 tests. The unrelated live Claude gallery check is ignored by default and was not run. `cargo test --locked -p e-native-ui --lib content::rich::` passed both tests. `cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets` (existing warnings), `git diff --check` and `cargo build --locked -p e-desktop --bin e-desktop` passed. Builds used an isolated target, offline resolution and no debug symbols.

Windows hidden acceptance: 11,209 UTF-8 bytes of Chinese Markdown with headings, dividers, fenced code and a separately parsed table, followed by 18 exchanges. At 2400 × 1600, scroll up 21 times, down 18 and up 19 at 300 physical px per step. The baseline emptied the message area twice per chat. On re-entry the Bot thumb went 48 → 225 → 48 px, ordinary 65 → 304 → 65 px. Fixed runs held 48 and 65 px respectively; overlap matched a 300 px displacement in all 44 adjacent screenshot pairs sampled around the crossings. First discovery of a previously unmeasured long row still corrects the range once. Resized to 1860 × 1440, scrolled, clicked return, sent a fixture message and checked the simulated reply and composer. Both fixed runs kept their original hidden PID and closed normally. The ordinary baseline run timed out after capturing both crossings; only the fixed runs are used for resize and tail acceptance. No live service, OS input injection or visible-window timing test. Current documentation already specifies these behaviors; no contract or architecture change.
