<!-- doco:lifecycle v=1 created-at=2026-12-18T08:45:12Z completed-at=2026-12-18T09:12:18Z archived-at=2026-12-21T07:26:15Z -->
# desktop-interaction-cost

## Purpose
Scrolling through restored, wrapped tool groups repeatedly measures the same labels. Switching to Keyboard Shortcuts builds every action, and Settings interactions still lay out messages underneath. The existing Windows workload also combines automatic TestApp redraws with a forced draw, obscuring the cost of each.

## Scope and acceptance
Separate input-driven work from a forced scene build, count renders and publish per-page results. Compare identical calibrated workloads before and after in alternating Release processes. Reduce repeated work for restored groups, virtualize variable-height shortcut rows, and reuse eligible, unchanged transcript work behind Settings. Preserve visible content, interaction, accessibility, scrolling, live updates and style changes. Do not change service, storage, renderer, key mappings or motion policy. Update the measurement guide; no new public behavior.

Require evidence of lower representative scrolling and shortcut-page costs and less background work, with spread and limitations reported, not CI latency gates. Verify the actual wrapped fixture, scrolling, hover and page transitions, existing session and viewport checks, and independent hidden-window QA of shortcut editing, scrolling and modal dismissal. Reject stale or missing content as an optimization. GPU presentation and live-provider latency are out of scope.

## Result
The workload now separates automatic and forced rendering and reports switch destinations. Restored file targets reuse shaped labels without freezing the workspace behind Settings. Keyboard Shortcuts renders a measured window of variable-height actions. Five paired Windows Release runs reduced median CPU operation time by 21% for scrolling and 13% for opening Shortcuts. Independent hidden-window QA passed, with a final replay after correcting fractional zoom rounding. Scoped tests matched the reference, including two existing failures in picker focus and dictation. Display latency was not measured.
