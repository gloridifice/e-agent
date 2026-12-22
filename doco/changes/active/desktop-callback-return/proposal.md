<!-- doco:lifecycle v=1 created-at=2026-12-22T00:00:00Z completed-at=- archived-at=- -->
# desktop-callback-return

## Purpose
Desktop currently presents a task result when the child or command stops, even if its callback is paused or still waiting for the parent. Keep the task in place until the parent actually starts processing the callback.

## Scope and acceptance
- Keep the strip row and any nested child row with a static return arrow. In the strip, freeze elapsed time and replace Running and Stop with Queued and a single-click discard button. Commands do not get nested rows.
- Discard only a pending callback before reservation. It must never enter the parent context or return on resume. Preserve the child history or command log and reject a discard that loses the race with delivery.
- On correlated parent admission, move the arrow and name to the result line in about 225 ms. Collapse the old row and reveal the summary. For scrollback, offscreen endpoints, replay and reduced motion, switch without a flight or a scroll jump.
- Retain queued rows across reconnects, including while wake-ups are paused. Apply one transition per task in a delivered batch. Child failure and cancellation are separate from callback delivery failure and do not imply a successful unread result.
- Preserve the TUI, scheduling, callback contents, durable consumption and recovery rules. Replace client and service binaries together; no storage migration.

## Result
Pending — not completed.
