<!-- doco:lifecycle v=1 created-at=2026-12-14T11:41:15Z completed-at=2026-12-21T07:24:51Z archived-at=2026-12-21T07:26:03Z -->
# desktop-conversation-flow

## Purpose
Keep live work visible without mixing temporary state into conversation history. Make agent selection, context consumption, output links and starting over predictable in native desktop sessions.

## Scope and acceptance
Show agent marks and terminal-style context usage. Copy Markdown destinations and detected web URLs; open validated web, file and directory targets explicitly. Only the /new command replaces an idle tab, retaining searchable history and the selected route. Preserve busy tabs. Pin active children and editable waiting prompts above the composer. Idle sends must not flash a queue entry. Replace settled children with a compact one-line return. Keep server scheduling authoritative and terminal interaction unchanged. No general bare-path detection or full child result viewer.

## Result
Delivered conversation context and agent marks, slash-new behavior, output link gestures, queue controls and child-task presentation. Scoped Desktop, TUI and Codex tests passed, including queue edits, child snapshots and handoff. A Windows fixture confirmed the Pi mark, link decorations and composer summary. Live OS file launches and manual queue editing were not exercised.
