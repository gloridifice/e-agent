<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2026-12-18T05:13:57Z completed-at=- archived-at=- -->
# desktop-context-menus

## Purpose
Make clipboard, tab and workspace actions discoverable at their targets. Today only some editors and project rows offer menus, and a dock menu acts on the active tab rather than the one under the pointer.

## Scope and acceptance
Use the desktop option surface, localized labels, effective shortcuts and standard dismissal/navigation. Preserve direct Markdown link gestures. Do not change TUI, browser replica, storage or service behavior.

- Copy selected text in its original pane, or the targeted message, Markdown block, Preview source or restored path. Never offer masked Preview data. Retain hover controls.
- Offer standard editing actions throughout text fields, including composer padding and queued edits. Preserve selection, focus and specialized paste handling. Unavailable editing actions must not execute.
- Right-click tabs, empty strips, project and conversation rows without activating them. Target individual and same-dock bulk closes at conversations, not standalone terminals or project tabs. Preserve drafts, running agents, terminal confirmation and queue-edit guards. Keep sidebar destructive actions distinct.
- Support panel management, terminal clipboard operations without accidental interrupt, and image and file actions including original image copy, viewer Save As, draft-only mutation and read-only sent cards.
- Verify with a desktop build, focused checks and hidden fixture interaction. Update the desktop interaction contract.

## Result
Pending — not completed.
