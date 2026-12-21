<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T09:24:08Z completed-at=2026-12-21T08:07:29Z archived-at=2026-12-21T08:07:33Z -->
# desktop-history-prefetch

## Purpose
A single IPC history frame often shows less than one turn. Reading earlier messages requires repeated clicks.

## Scope and acceptance
Desktop opens saved sessions with about 50 recent records or all available history if shorter. Scrolling up near the beginning automatically prepends another batch without a button or losing the reading position. Stop at exhaustion and keep one older-page request outstanding per subscription. Leave storage, IPC and terminal behavior unchanged.

## Result
Desktop loads a bounded initial batch of about 50 recent records and requests older batches while the reader scrolls up. History pagination retains the reading anchor and remains bounded to one outstanding request.

Verification: `cargo test --locked -p e-desktop --bin e-desktop -- context_menu_ scrollback_requests_history paging_ gallery_ temporary_session_delete --test-threads=1` passed 14 tests, with one unrelated native gallery case ignored. The GPUI scrollback case checked an older-page request, intervening wheel input, preserved item position and no further request after exhaustion. The shared client contract documents the single-page fence.
