<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-25T06:58:49Z completed-at=- archived-at=- -->
# Desktop conversation reminders

## Purpose
Desktop users need a reminder to return to a conversation that survives reading and restarting without crowding the sidebar's time and worktree indicators.

## Scope and acceptance
- On an unmarked Desktop sidebar conversation, show the approved narrow T-O-D-O lettering in gray on hover immediately before the existing trailing action. Clicking marks only that conversation without selecting it or triggering the row action.
- While marked, replace the leading status glyph, even the running animation, with yellow T-O-D-O. Do not reserve trailing space for it. Clicking the leading glyph clears the mark without navigation and reveals the current underlying status.
- Persist the mark in Desktop-local state by stable conversation identity across restarts. Clear it on the next successful user message submission to that conversation, not on failed sends, opening, reading, switching, restoration, agent updates or sends elsewhere.
- Preserve status semantics, unread state, ordering, time and worktree indicators. No pinning, filters, tab changes, server synchronization, TUI or mobile changes. Update the current Desktop presentation and interaction contracts.
- Exercise the native Desktop demo only, including hover, toggling, running-state precedence and sending. Report what the isolated demo can and cannot verify. The user owns final acceptance; keep this change active pending their review.

## Result
Implemented in native Desktop. Final user acceptance is pending; this change remains active.

Verification: `cargo build --locked -p e-desktop --bin e-desktop` and the scoped Doco check passed. A hidden Windows fixture verified hover and toggling without selecting the row, running and unread status restoration, time and worktree indicators, persistence across restarts, and clearing only the destination of an accepted send. A rejected send left both the draft and reminder intact. No live service, LAN host, or native agent was exercised.
