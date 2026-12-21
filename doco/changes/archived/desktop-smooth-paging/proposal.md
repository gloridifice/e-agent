<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T03:23:31Z completed-at=2026-12-21T08:11:15Z archived-at=2026-12-21T08:11:21Z -->
# desktop-smooth-paging

## Purpose
Instant desktop page jumps make it hard to keep track of overlapping content.

## Scope and acceptance
Animate desktop Page Up/Down by 90% of the viewport in the project tree, transcript and Preview. Use exponential decay (95% in 200 ms). Accumulate repeats, reverse from the visible position and yield to wheel or drag input. Respect bounds, restore tail following at the bottom and keep reduced motion and start/end jumps immediate. Preserve shortcut ownership and direct pointer scrolling.

## Result
Delivered smooth desktop paging for the project tree, transcript and Preview, including interruption by direct input and reduced-motion behavior.

Verification: Scoped Desktop GPUI tests passed for focus ownership, Preview and project paging, wheel interruption and reduced motion. The `desktop_keyboard_ownership_and_live_editing` case also checked ordinary and virtual transcript paging, the 200 ms curve, repeated paging, reversal, start/end and restored tail following. `cargo fmt --all --check` passed.
