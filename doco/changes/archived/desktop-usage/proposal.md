<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-17T10:22:30Z completed-at=2026-12-21T08:24:49Z archived-at=2026-12-21T08:24:53Z -->
# desktop-usage

## Purpose
Desktop users cannot see when an enabled subscription is about to run out without leaving their conversation.

## Scope and acceptance
Use bounded, detached native reads for enabled Codex, Claude Code and Antigravity accounts, independent of chats. Refresh periodically and discard results after disable. Do not send prompts, manage credentials, persist usage or change conversation support. Show available data only: center compact meters below the project list without a divider. At default zoom, use 13.6 px icons and 2 px ring strokes. Use the activity tone (Umber in Ferra) for icons and tracks and activity detail (Bark) for normal remaining capacity. Display the lowest remaining window, draining clockwise from full at 100% to empty at zero, with low-quota warnings. Hover or pin details with reset times. Verify normalization and native Windows rendering including registration subsets; keep fixtures offline.

## Result
Desktop displays available subscription windows from detached Codex, Claude Code and Antigravity reads in compact sidebar meters, with expandable reset details. Disabled agents are removed from the display; usage is not persisted as conversation data.

Verification: The three scoped e-server usage normalization tests passed for Codex, Claude Code and Antigravity. In a hidden Windows mock at 1500 × 1000 and 125% scale, the three meters appeared; disabling Codex in Agent settings left the other two. Hovering and pinning the Claude Code meter displayed its two synthetic remaining windows and reset times. The fixture remained hidden and used no account or network. `cargo fmt --all --check` passed.
