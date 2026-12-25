# Execution tasks

- [x] 1.1 Extend universal question metadata in `e-runtime`
  - Design: [implementation](implement.md#31-e-runtime)
  - Acceptance: `QuestionOption.recommended`, `Question.allow_other`, and `InteractionEvent::Question.follow_up` exist with `#[serde(default)]`, and existing crates compile cleanly.

- [x] 1.2 Update `e-server` question validation and follow-up question routing
  - Dependencies: 1.1
  - Design: [implementation](implement.md#45-antigravity-ask_question--server-follow-up-questions)
  - Acceptance: `Action::AnswerQuestions` validates generically against `Question` fields (`options`, `multi_select`, `allow_other`) without hardcoded Pi-only limits; `follow_up: true` questions survive `TurnEnd`, replay in snapshots, submit formatted answers as a normal prompt with `QuestionResolved`, and clear cleanly on cancel, ordinary send, or binding retirement; Full access never auto-answers questions.

- [x] 1.3 Align Codex, Pi, and Antigravity adapters with universal questions
  - Dependencies: 1.1, 1.2
  - Design: [implementation](implement.md#45-antigravity-ask_question--server-follow-up-questions)
  - Acceptance: Codex propagates `allow_other: q.is_other` (and supports optional custom note when `is_other`); Pi enables `input` and `editor` in shared sessions; Antigravity parses pending `ask_question` calls, settles `end_turn` without tripping `session.uncertain`, emits `InteractionEvent::Question { follow_up: true, .. }`, and advertises `questions: Support::Available`. Scoped adapter tests pass.

- [x] 2.1 Wire structured questions through `e-desktop` port and live driver
  - Dependencies: 1.1
  - Design: [implementation](implement.md#32-e-desktop-port-cratese-desktopsrcportrs)
  - Acceptance: `port.rs` exposes `QuestionPrompt`, `Event::Questions`, `Command::AnswerQuestions`, and `Command::CancelQuestions`; `live/decisions.rs` publishes structured parent and child question prompts with nonce fencing instead of `e -r` terminal notices, and routes submit/cancel back to `e-server`.

- [x] 2.2 Implement `e-desktop` inline question panel, composer gating, keyboard shortcuts, and motion
  - Dependencies: 2.1
  - Design: [implementation](implement.md#41-layout--visual-contract-uiconversationrs--uiconversationquestionsrs)
  - Acceptance: Borderless, theme-aware compact question panel renders immediately above the composer and below queue/child strips; supports single-select, multi-select, recommended badges, inline descriptions, collapsible `+ 其他 / 补充说明`, free-text questions, multi-question navigation tabs and review step, collapse/expand, keyboard controls (`1`-`9`, `Enter`, `Esc`), updated bottom hints, composer draft preservation with ordinary send disabled, and native Desktop motion honoring `reduce_motion`.

- [x] 2.3 Integrate question scenarios into `e-desktop` demo driver and fixture
  - Dependencies: 2.2
  - Design: [implementation](implement.md#35-e-desktop-demo-cratese-desktopsrcdemors)
  - Acceptance: `demo.rs` parses optional `questions` on `Fixture` and handles `AnswerQuestions`/`CancelQuestions` interactively; `demo.json` includes top sessions for both the 3-question flow and the stacked queue + child task + subtask question layout.

- [x] 3.1 Synchronize current docs and run scoped verification and desktop build
  - Dependencies: 1.2, 1.3, 2.2, 2.3
  - Design: [implementation](implement.md#6-verification-and-documentation-impact)
  - Acceptance: Relevant current specs (`runtime-and-adapters.md`, `interaction-and-sessions.md`, `presentation.md`) reflect delivered behavior; `doco check desktop-question-panel` passes; scoped tests across affected crates pass; `cargo build -p e-desktop` succeeds cleanly. Keep the doco change active for user visual acceptance in the demo.

## Verification
- `doco check desktop-question-panel`, workspace format and Clippy, and `cargo build -p e-desktop` passed. Doco reports inline path-reference warnings; Clippy reports warnings. The mock executable is available at `target/debug/e-desktop.exe`.
- Scoped tests passed: runtime and adapter unit suites; Codex `stop-reviews` and service `shared-steering`; Pi extension-stop, installed Pi 1.10.0 extension questions over loopback, and service `callback-delegation` and `steering`; Antigravity service `follow-up-questions` and `managed`; server remote decision projection; client conversation projection; TUI `question`; Desktop `session_trace_v1` and `stale_click_cannot_answer_a_replacement_and_final_replaces_stream`.
- Hidden Windows smoke: reviewed both bundled mock sessions at 1500×1000 and an 840×900 resize. Checked draft-only Enter and newline, option shortcuts, notes, review editing, collapse/expand, draft preservation after submit and cancel, and transcript → queue → child → questions → composer stacking. A reduced-motion split with panes under 480 logical pixels verified hidden option digits, immediate collapse, and direct single-question submission. Screenshots are under `target/qa/desktop-question-panel/`.
- Codex and Antigravity used protocol fixtures, not hosted inference. User visual acceptance remains pending; the change stays active.
