<!-- doco:lifecycle v=1 created-at=- completed-at=2026-12-21T07:24:52Z archived-at=2026-12-21T07:26:22Z -->
# Desktop settings and model picker

## Purpose

Desktop has a small settings menu, Chinese-only controls and a flat model list that cannot edit shared preferences.

## Scope and acceptance

Open a dismissible two-pane modal from existing settings entries, switch desktop English/Chinese immediately and remember it independently of the terminal. Retain layout and motion controls. Browse providers grouped by agent and models separately, including backend defaults. Support mouse actions, arrows, Enter, layered Escape, Shift+D for startup and per-model effort defaults on hovered or keyboard-focused rows, other uppercase letters for mark toggling and lowercase exact selection, plus letter capture and removal from the overflow menu. Persist shared startup, default efforts and marks without changing the open route or unrelated settings. Report failed writes, isolate fixtures and retain DSH restrictions. No global letter shortcuts, native configuration edits or translation of conversation content.

## Result

Implemented independent bilingual desktop settings, the grouped two-column picker and shared startup and letter edits. Desktop tests, formatting and workspace Clippy passed. Windows fixture checks verified immediate language switching, restoration on restart, keyboard navigation, default editing, letter capture and quick selection.
