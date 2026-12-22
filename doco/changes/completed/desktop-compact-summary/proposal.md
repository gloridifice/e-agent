<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-22T08:12:50Z completed-at=2026-12-22T08:34:56Z archived-at=- -->
# Desktop Compact tool summary

## Purpose
Compact activity groups use two lines during live work and hide the latest call when they close. Use one disclosure row that shows what the group last did.

## Scope and acceptance
- In Desktop Compact mode, a folded group with tools shows the latest individual call, including after closure and history restore. Later thinking does not replace it. The whole row opens the group, even for a single call.
- The expanded header counts calls, not thoughts or temporary progress. Keep the existing rows, file grouping and member Preview targets. New activity and group closure do not undo manual expansion. The header folds the group again.
- Replace live summary text with the existing desktop title slide and fade. Keep the row and its hit area still, use the newest call when updates arrive in a burst, and do not restart on same-call updates or replay. Respect reduced motion.
- Keep pure-thinking groups, Standard mode, and non-Desktop clients unchanged. Verify the row plan and exercise the disclosure and live summary in the hidden Windows desktop.

## Result
Delivered the one-row tool disclosure, the expanded call count, and the shared title transition in Desktop Compact mode. Standard mode and the mobile renderer are unchanged.

Verification: The locked Desktop build, workspace format check, four activity row tests, and two transcript anchor/Preview tests passed. Hidden Windows fixtures (1100×900 and 760×900) confirmed history, expansion and collapse, single-call groups, independent Preview selection, and truncation. A temporary scripted live fixture (1100×720) confirmed the transition in both list layouts, immediate replacement with reduced motion, and that expansion survives a live group closing.
