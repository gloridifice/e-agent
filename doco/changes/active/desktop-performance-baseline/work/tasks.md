# Execution tasks

- [ ] 1.1 P0: Capture plain Release process baselines.
  - Acceptance: Per-PID CPU and memory recorded for 60 s each on empty, ordinary, long, unfocused, minimized and post-stream windows; include a 30 min soak.
- [ ] 1.2 P1: Add opt-in desktop Tracy zones, plots and timing markers.
  - Acceptance: Default and profiling builds work; runtime gating and an actual exported trace confirm probe behavior without driving redraws.
- [ ] 2.1 P2: Automate deterministic fixtures and interactive workloads.
  - Acceptance: Validate four sizes, streaming, cold and warm navigation, scrolling, input, resize, tools and preview where available; isolate live state.
- [ ] 2.2 P3: Run and summarize resource, presentation and latency captures.
  - Dependencies: 1.1, 1.2, 2.1
  - Acceptance: Report repeated runs, tails, long frames, startup and switching milestones, streaming under interaction, isolated live comparison and retention after 200 switches and 100 preview cycles.
- [ ] 3.1 P4–P5: Investigate hotspots and rank recommendations.
  - Dependencies: 2.2
  - Acceptance: Correlate representative stalls with trace zones and counters; refine probes where needed. Separate evidence from hypotheses. Do not optimize.
- [ ] 3.2 Verify delivery and document the workflow.
  - Dependencies: 3.1
  - Acceptance: Verify builds, trace export and summary against raw data, update the performance guide, record limitations and run Doco validation.

## Verification

Pending execution.
