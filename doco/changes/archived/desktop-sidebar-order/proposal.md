<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-17T04:40:40Z completed-at=2026-12-17T05:08:39Z archived-at=2026-12-21T07:27:02Z -->
# desktop-sidebar-order

## Purpose
Desktop users need a stable reading order independent of session activity and tab layout.

## Scope and acceptance
Drag ordinary projects as units and conversations within their group, including the pinned temporary group. Children follow their parent. Show a ghost, moving gap, insertion line and edge scrolling. Preserve clicks, selection, work and tabs; reject filtered, cancelled and out-of-scope drops. Keyboard navigation follows the result. Restore local order on restart, retain hidden rows and append new conversations. No workspace migration or service changes. Verify with native fixtures and compare interaction costs against baseline.

## Result
Delivered desktop-only project and conversation sorting with local restoration.

Verification: Five focused Release tests passed, including cancellation, cross-group rejection and navigation. Hidden Windows fixtures at 1500 × 1000 verified ordering, temporary sessions, search, action buttons, edge scrolling with 250 rows and restart with reordered input and a new session. Three alternating Release workload pairs showed no consistent slowdown. Median process P95 in ms (baseline → change): Settings hover 10.70 → 9.79, switch 12.63 → 12.00, transcript scroll 12.88 → 10.75. Hidden 250-row hover timings varied across runs (P95 ranges 77–107 vs 78–110 ms including dispatch and frame wait). These checks do not measure GPU presentation latency.
