<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T03:23:31Z completed-at=- archived-at=- -->
# desktop-smooth-paging

## Purpose
Instant desktop page jumps make it hard to keep track of overlapping content.

## Scope and acceptance
Animate desktop Page Up/Down by 90% of the viewport in the project tree, transcript and Preview. Use exponential decay (95% in 200 ms). Accumulate repeats, reverse from the visible position and yield to wheel or drag input. Respect bounds, restore tail following at the bottom and keep reduced motion and start/end jumps immediate. Preserve shortcut ownership and direct pointer scrolling.

## Result
Pending — not completed.
