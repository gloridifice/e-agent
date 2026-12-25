<!-- doco:lifecycle v=1 created-at=2026-12-25T06:36:50Z completed-at=2026-12-25T08:16:20Z archived-at=- -->
# desktop-question-panel

## Purpose
`e-desktop` currently renders structured agent questions only as plain-text notices asking the user to take over in a terminal with `e -r`, and Antigravity's native `ask_question` tool leaves an open pending tool call at `end_turn`, blocking the conversation with an unconfirmed-settlement error. Meanwhile, Codex and Pi already emit structured `InteractionEvent::Question` batches through the shared session server, and both parent and child agents can ask structured questions.

Adding a universal inline question panel to `e-desktop` (along with minimal protocol metadata and Antigravity/Codex/Pi adapter alignment) lets users answer single-select, multi-select, custom/note, and free-text questions directly in Desktop without switching to the terminal, while fixing Antigravity `ask_question` end-to-end.

## Scope and acceptance

### Deliverables
- **Universal question metadata (`e-runtime`)**: Add `allow_other: bool` to `Question`, `recommended: bool` to `QuestionOption`, and `follow_up: bool` to `InteractionEvent::Question` (all `#[serde(default)]`).
- **Server question routing (`e-server`)**:
  - Validate `Action::AnswerQuestions` from `Question` fields (`options`, `multi_select`, `allow_other`) rather than hardcoding Pi-only option restrictions.
  - Support `follow_up: true` questions cleanly after `end_turn`: keep them active across `TurnEnd`, convert `Action::AnswerQuestions` into a normal follow-up prompt submission + `QuestionResolved`, and clear on `Action::CancelQuestions`, a new ordinary submission, or binding retirement.
  - Keep permission approvals and questions strictly independent (Full access never auto-answers questions).
- **Adapter alignment (P1)**:
  - **Codex**: Populate `allow_other` from native `isOther`.
  - **Pi**: Enable `input` and `editor` extension UI requests in shared sessions alongside `select`.
  - **Antigravity**: Recognize pending `ask_question` tool calls on `end_turn`, settle the turn cleanly without marking detached work unconfirmed, and emit `InteractionEvent::Question` (`follow_up: true`) with parsed choices, multi-select, recommended flags, and `allow_other: true`.
- **Desktop universal question panel (`e-desktop`)**:
  - Replace the terminal-handover notice in `live::decisions` with structured parent and child question prompts over the frontend port (`Event::Questions`, `Command::AnswerQuestions`, `Command::CancelQuestions`).
  - Render a compact, borderless, theme-aware inline question panel fixed immediately above the composer, always below transcript rows, queued messages (ASAP/AfterTurn), and child task progress strips.
  - Keep the composer visible and editable for drafts while disabling ordinary message sending until questions are resolved; preserve the draft without auto-sending after answers are submitted.
  - Support single-select, multi-select, recommended markers, inline descriptions, collapsible `+ 其他 / 补充说明` custom/note input, free-text questions, multi-question tab navigation and review summary, collapse/expand, keyboard shortcuts (`1`-`9`, `Enter`, `Esc`), and bottom key hints.
  - Integrate native Desktop motion (entrance/exit, collapse/expand, `SlidingHighlights` on question tabs, in-place option fade, step transition) honoring `reduce_motion`.
- **Desktop demo integration (`e-desktop --mock`)**:
  - Support structured question fixtures and interactive answer/cancel handling in `demo.rs`.
  - Add top demo sessions in `demo.json` covering the approved 3-question flow and the stacked queue + child task + subtask free-text/choice question layout for direct visual acceptance.

### Non-goals
- Claude Code `AskUserQuestion` and Cursor `AskQuestion` native CLI probing and protocol mapping (follow-up work reusing this protocol and UI).
- DSH native question protocol investigation.
- Static browser replica (`website/replica`) changes.

### Observable acceptance
- Running `e-desktop --mock` opens with interactive question demo sessions ready for visual and keyboard/pointer inspection.
- In `e-desktop`, the bottom stack order is strictly: transcript -> queue strip -> child task rows -> question panel -> composer -> bottom shortcut row.
- Answering, editing in review, collapsing/expanding, drafting in the composer while blocked, and submitting or cancelling all work smoothly with animations and reduced-motion support.
- Codex (`requestUserInput`), Pi (`select`/`input`/`editor`), Antigravity (`ask_question`), and child-task `ChildReview::Questions` route through the same Desktop question panel without terminal takeover.
- Antigravity `ask_question` settles `end_turn` cleanly instead of locking the session with unconfirmed detached work.

### Intentional contract changes
- `doco/specs/runtime-and-adapters.md`: Document Antigravity `ask_question` post-turn question handoff and Pi shared `input`/`editor` support.
- `doco/specs/interaction-and-sessions.md`: Document Desktop inline question answering, composer draft preservation while blocked, and keyboard interaction.
- `doco/specs/presentation.md`: Document Desktop question panel placement immediately above the composer and below queue/child strips.

## Result
Completed — delivered the universal Desktop inline question panel (immediately above the composer, below queue and child task strips, with draft preservation, keyboard shortcuts, and reduced-motion-aware native animations), aligned Codex (`allow_other`), Pi (shared `select`/`input`/`editor`), and Antigravity (`ask_question` clean `end_turn` settlement and follow-up prompt routing), updated current specs (`runtime-and-adapters.md`, `interaction-and-sessions.md`, `presentation.md`), and integrated interactive demo sessions into `e-desktop --mock`.

Verified with scoped runtime, adapter, server, client, TUI, and Desktop tests, installed Pi loopback checks, Windows hidden UI verification across wide/narrow/reduced-motion layouts, `doco check`, `cargo build -p e-desktop`, and interactive user visual acceptance in the launched Desktop demo. Codex and Antigravity used protocol fixtures rather than hosted inference.
