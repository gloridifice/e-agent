<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-21T07:28:41Z completed-at=2026-12-21T07:44:57Z archived-at=- -->
# desktop-project-history

## Purpose
A hidden local conversation can be found through global search, but its project has no list of previously hidden conversations or a way to restore a row without opening it.

## Scope and acceptance
- Open a compact, themed, searchable history popover from the clock on an ordinary local project. List only hidden saved conversations in that project, newest hide first, including after restart. Group the last seven local calendar days by date and earlier or undated entries under Older. Never use activity time as a fabricated hide time.
- Restore a row without opening a tab. Confirm deletion by title and remove only that conversation and its same-directory delegated history. Require exclusive leases and preserve work, drafts, other conversations, workspace files and native agent history. Keep the row available on rejection for retry.
- Leave tab-only closure, remote workspaces and temporary sessions unchanged. Verify the interaction in an isolated native fixture and exercise the storage admission boundary with real disposable storage.

## Result
Delivered the project clock and hidden-session popover with persistent hide order, title filtering, row-only restoration and confirmed offline deletion. Undated layout entries remain accessible under Older.

## Verification

Verified in a hidden native Windows fixture at 1500 × 1000: tab-only close left its row visible; hidden rows sorted newest first after restart; a nine-day-old row appeared under Older; title search was case-insensitive; a 27-row history scrolled; restoring did not open a tab; Escape cancelled deletion; confirmed deletion removed the entry from both the popover and global search. `cargo test --locked -p e-agent-store --lib delete` passed three storage tests, including deletion with a leased sibling and rejection for a protected draft.
