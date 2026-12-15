<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-15T09:24:08Z completed-at=- archived-at=- -->
# desktop-history-prefetch

## Purpose
A single IPC history frame often shows less than one turn. Reading earlier messages requires repeated clicks.

## Scope and acceptance
Desktop opens saved sessions with about 50 recent records or all available history if shorter. Scrolling up near the beginning automatically prepends another batch without a button or losing the reading position. Stop at exhaustion and keep one older-page request outstanding per subscription. Leave storage, IPC and terminal behavior unchanged.

## Result
Pending — not completed.
