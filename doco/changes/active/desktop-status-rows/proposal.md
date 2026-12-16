<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-16T02:30:04Z completed-at=- archived-at=- -->
# desktop-status-rows

## Purpose
Centered notices separate compaction results from their starts and omit retry timing. Keep each operation readable in place.

## Scope and acceptance
In the native desktop transcript, show one left-aligned icon and text row per operation. Animate inward corners for compaction and a red rotating bar for retry. Match terminal retry wording, including available attempts, wait and reason. Stop motion on settlement, dim successful rows and keep failures red. Respect reduced motion and avoid replaying historical work. No changes to backend events, terminal or website.

## Result
Pending — not completed.
