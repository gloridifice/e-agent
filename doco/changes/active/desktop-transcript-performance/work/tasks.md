# Execution tasks

- [x] 1.1 Virtualize history and defer historical Read details.
  - Acceptance: Preserve inline composer, grouped calls and live behavior; avoid offscreen construction and implicit Read loading.
- [x] 2.1 Verify and synchronize presentation.
  - Acceptance: Check release interaction, timing, scoped regressions and report unavailable measurements.

## Verification

Verification: `cargo build --release -p e-desktop`, `cargo test -p e-desktop --release --bin e-desktop -- content:: live::transcript::` (12 passed), `cargo fmt --all --check`, `cargo clippy --workspace --all-targets` (unrelated warnings), and desktop Clippy with Tracy passed. Updated the native Preview contract.

Windows, balanced power, 96 DPI, 144 Hz primary display, 2541823 baseline vs working tree including concurrent attachment changes. The [desktop benchmark driver](../../../../../tools/desktop-perf/run.py) with `optfinal --scenario interaction --seconds 3` validated the Release fixture at 20/200/2000/10000 items. PID-targeted screenshots confirmed plain path, explicit Read selection with highlighted detail, scrolling away and back to the inline composer, and simulated streaming. Isolated live attach succeeded using a temporary benchmark helper creating the private directory through the storage API; the unmodified helper failed the state ACL check.

Separate local Release QPC probes (Tracy off; 5 s warmup, standard scroll input) measured render entry to root paint callback at 2,000 items: P95 71.4 ms (20 samples) before and 4.3 ms (151 samples) after, before final anchor and row-invalidation refinements. Callback gap P95 remained 31.5 ms. These are not display timings. PresentMon exited without frames; no RTX 3070 or real provider run. Local evidence under target/desktop-perf/{baseline1,diag2,diag3,v2,optlive,optfinal}.
