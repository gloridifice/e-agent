<!-- doco:lifecycle v=1 created-at=2026-12-14T02:33:30Z completed-at=- archived-at=- -->
# desktop-performance-baseline

## Purpose
The terminal timing probes do not measure the Windows GPUI desktop. Establish repeatable resource, frame pacing and interaction baselines before choosing responsiveness optimizations.

## Scope and acceptance
Deliver P0–P5: an uninstrumented Release baseline, optional desktop Tracy instrumentation, deterministic workloads and automation, measured runs, targeted follow-up traces and an evidence-based bottleneck report. Exclude P6 optimizations, renderer forks and changes to user sessions, storage or IPC.

- Record idle, background, minimized and active CPU and memory, including retention after repeated interactions. Separate desktop and isolated live service costs.
- Measure startup, cold opens, warm tab switches, scrolling and streaming at multiple history sizes. Distinguish UI work from displayed frames and quantify tail latency and long frames. Validate the intended content actually appeared.
- Provide repeatable commands, raw local captures, a summary with provenance, bottleneck evidence and ranked recommendations. Missing measurements are explicitly unavailable, not estimates or passing checks.
- Support `cargo build -p e-desktop --release --features tracy` with runtime opt-in `EAGENT_TRACY=1`. Default builds do not require Tracy. Document the workflow in the performance guide.

## Result
Pending — not completed.
