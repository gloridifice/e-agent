<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-17T08:47:29Z completed-at=2026-12-21T08:19:21Z archived-at=2026-12-21T08:19:25Z -->
# desktop-compact-tools

## Purpose
Long tool runs crowd the desktop conversation while work is in progress. Offer a quieter view without changing the default or losing access to calls.

## Scope and acceptance
Desktop Appearance offers Standard (existing default) and Compact, applied immediately to all chats and saved locally. In Compact, keep thinking visible, show only the latest live tool and let users expand all calls. Preserve manual expansion across incoming calls. Restore context compaction as a closing boundary in both modes without folding on retry. At closing boundaries collapse even a single call into an expandable count of calls, not grouped rows. Preserve Preview and source records. Update presentation and desktop state contracts; no TUI, service or protocol changes.

## Result
Delivered a persisted Desktop activity display preference with Standard and Compact modes, live expansion, closure folding and preserved Preview selection. Retry remains distinct from a closing boundary.

Verification: The scoped Desktop row tests `compact_counts_mixed_work_and_closes_live_expansion` and `only_closed_runs_fold_and_expanding_recovers_original_preview_indices` passed. The appearance preference round-trip test passed. The earlier independent Windows hidden-fixture review of the shared message layout verified Standard → Compact → Standard transitions without moving the visible progress anchor; it also checked mixed work expansion and Preview. `cargo fmt --all --check` passed.
