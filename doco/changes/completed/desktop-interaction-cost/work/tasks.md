# Execution tasks

- [x] 1.1 Calibrate the existing interaction workload and document the metrics.
  - Acceptance: Same checks, separate timings and automatic/forced render counts, per-page results and a Release reference binary before product changes.
- [x] 2.1 Reuse measured layout for settled read/edit targets.
  - Dependencies: 1.1
  - Acceptance: Faster representative scroll; preserve wrapping, target identity, Preview, anchoring and live paths.
- [x] 2.2 Virtualize the Keyboard Shortcuts list.
  - Dependencies: 1.1
  - Acceptance: Lower switch cost; scrolling, filtering, capture, scope grouping and pending changes still work.
- [x] 2.3 Cut redundant work behind Settings.
  - Dependencies: 2.1
  - Acceptance: Less repeated backdrop work with fresh content on change and dismissal. No frozen live workspace.
- [x] 3.1 Verify the integrated result and obtain independent QA.
  - Dependencies: 2.1, 2.2, 2.3
  - Acceptance: Paired Release evidence, scoped checks, hidden Windows workflow acceptance and current-document review per [design](implement.md).

## Verification

- 1.1: `cargo test --locked --release -p e-desktop --bin e-desktop desktop_interaction_v1 -- --ignored --nocapture` on 3f1f8e9 with the calibrated test, then the candidate. Five alternating pairs of separate processes on Windows, i9-13900HX, balanced power, Rust 1.99.1, no profiler. Each run kept 2,000 items, 375 rows, a 302 px wrapped group, hover paint, page and movement checks. Settings rendered 1+1 times per operation. Scrolling rendered 2+1 for 144 samples and 1+1 for 16, unchanged.
- 2.1–2.3: Median operation P50/P95 in ms, reference → candidate: scroll 6.007/7.030 → 4.768/5.637; shortcuts 7.164/7.832 → 6.252/7.644; switch 5.121/7.369 → 4.594/6.553; hover 5.541/6.335 → 5.140/5.700. P95 ranges respectively 6.689–7.193 → 5.547–6.060, 7.496–8.369 → 6.856–8.152, 7.027–8.160 → 6.263–7.189 and 6.141–6.995 → 5.510–7.433. Hover tails were noisy. Not display latency.
- 2.1: Selecting adjacent restored read and edit targets showed the distinct expected paths. Matched GPUI per-leaf device rounding after a 105% zoom comparison. Final native captures after both clicks, zoom and resize to 1100 × 820 matched the reference pixel for pixel.
- 2.3: GPUI refresh bypasses cached scenes, and sliding highlights consume fresh bounds on every paint. Used the static-label fallback, not a frozen workspace. Before the fractional zoom rounding adjustment, three separate instrumented Release pairs on the same workload: median list prepaint plus paint behind Appearance declined from 1.578 to 1.150 ms per hover, with six transcript calls and two list passes in both. Hidden native 1500 × 1000, 125% DPI: reference and candidate initial, scrolled and dismissed transcript images were pixel-identical. A 390 px wheel input reached the same actions after increasing shortcut measurement to a page.
- 3.1: `cargo fmt --all --check`, scoped Release Clippy (`-p e-desktop --bin e-desktop --tests --no-deps`) and `git diff --check` passed. Release filters `shortcuts:: content::rows:: session_trace_v1 scrollback_stream_and_tool_workload_v1 --test-threads=1`: both binaries passed 43/45. The same two failures reproduce on the reference: picker focus restoration and the unconfigured dictation test’s empty command queue. Neither test nor behavior was changed. Updated the measurement guide; no other contract changes.
- 2.2 and 3.1: Independent s-model QA passed on the pre-rounding candidate. Replayed its 40 inputs and captured 37 frames on the final hidden Release build. Verified distinct wrapped targets and Preview, history navigation, light theme, zoom, resize and dismissal. Shortcut scrolling reached Working with fixed controls. Empty search, clearing, capture cancellation, staging Ctrl+Alt+F11 for the filtered Send after turn field and discarding back to Ctrl+Enter all worked. Hidden status and PID matched through clean shutdown. No provider traffic, real snapshot loading or live key file writes were exercised.
