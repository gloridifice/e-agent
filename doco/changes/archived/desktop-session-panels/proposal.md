<!-- doco:lifecycle v=1 created-at=2026-12-15T15:46:05Z completed-at=2026-12-15T16:27:10Z archived-at=2026-12-21T07:26:57Z -->
# Desktop session panels

## Purpose
A conversation can show only tool Preview beside its transcript. A terminal opened to help with that conversation instead takes workspace space and stays visible when the user switches conversations. Let the user choose the lifetime and placement without restarting a shell.

## Scope and acceptance
- Turn the existing Preview region into a per-conversation panel area. Keep tool Preview first, selected by default, not movable or closable. Put the inner tab strip at the **bottom** of the area, compact with a title and add action when Preview stands alone. Keep outer dock tabs on top and existing width, collapse, reveal, full-width and Preview behavior.
- Ctrl+T creates and focuses a new internal terminal for the current conversation. Ctrl+Shift+T creates a workspace terminal using existing dock placement. Both are configurable desktop actions with matching menus. Support multiple terminals, selection, close and return to the most recently used remaining panel. Switching conversations restores each one's selection and live instances. Background tool updates refresh Preview without taking selection or focus; explicit tool selection targets Preview, with double click revealing it.
- Move a terminal to a dock and back to a chosen open conversation with visible controls, never cloning or restarting the process. Docked terminals are independent of their former chat. Route keys, selection, scrolling and resizing to the correct visible surface. Confirm stopping detected busy tasks on panel or owning chat closure, protect temporary workspaces and never persist terminals or send their data to the agent.
- Native desktop only. No file or image viewers, nested dock trees, cross-container drag/drop, plugin API, restart restoration of terminals, TUI behavior, web replica or server changes.

## Result
Delivered the conversation panel area with bottom tabs, permanent tool Preview, configurable terminal shortcuts and live moves between conversations and workspace docks. Desktop fixtures and a Windows mock-window check verified selection, focus and process lifetime. Formatting, build, Clippy and binding checks passed. The desktop suite passed 80 of 81 tests; an existing Windows PTY exit timeout also reproduced on the unchanged baseline.
