<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-25T06:58:49Z completed-at=2026-12-25T15:47:54Z archived-at=- -->
# Desktop conversation reminders

## Purpose
Desktop users need a reminder to return to a conversation that survives reading and restarting without crowding the sidebar's time and worktree indicators.

## Scope and acceptance
- On a Desktop sidebar conversation, show the narrow T-O-D-O action on row hover immediately before the existing trailing action, in gray when unmarked and yellow when marked. Clicking toggles the reminder without selecting the conversation or triggering the row action. The trailing action gains a rounded hover fill and icon feedback.
- While marked, replace the leading status glyph, even the running animation, with a passive yellow T-O-D-O indicator. It is not clickable and has no button role or tooltip. Do not reserve trailing T-O-D-O space while the row is not hovered.
- Persist the mark in Desktop-local state by stable conversation identity across restarts. Clear it on the next successful user message submission to that conversation, not on failed sends, opening, reading, switching, restoration, agent updates or sends elsewhere.
- Preserve status semantics, unread state, ordering, time and worktree indicators. No pinning, filters, tab changes, server synchronization, TUI or mobile changes. Update the current Desktop presentation and interaction contracts.
- Exercise the native Desktop demo only, including hover, toggling, running-state precedence and sending. Report what the isolated demo can and cannot verify.

## Result
Implemented in native Desktop and accepted by the user after reviewing the visible demo. The trailing T-O-D-O action stays available on row hover for both marking and clearing, with a rounded hover fill and icon feedback suitable for its larger glyph. The leading yellow T-O-D-O indicator is passive and does not clear the reminder.

Verification: `cargo build --locked -p e-desktop --bin e-desktop`, `cargo fmt --all --check`, and the scoped Doco check passed. A hidden Windows fixture verified initial hover feedback, trailing-button toggling, marked-state hover persistence, passive leading-glyph clicks, and status restoration. Earlier fixture checks also covered running and unread status restoration, time and worktree indicators, persistence across restarts, and clearing only the destination of an accepted send; a rejected send left both the draft and reminder intact. The user reviewed the visible demo and accepted the hover styling. No live service, LAN host, or native agent was exercised.
