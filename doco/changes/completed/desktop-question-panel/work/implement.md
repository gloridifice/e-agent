# Implementation design

## 1. Baseline and goals

Baseline commit: `184922fd` on `master` (clean worktree `desktop-questions`, branch `feat/desktop-questions`).

Existing infrastructure already in place:
- `crates/e-runtime/src/agent/mod.rs`: `Question`, `QuestionOption`, `InteractionEvent::Question`, `InteractionEvent::QuestionResolved`.
- `crates/e-runtime/src/action.rs` & `crates/e-runtime/src/shared_session.rs`: `QuestionAnswer`, `Action::AnswerQuestions`, `Action::CancelQuestions`, `ChildReview::Questions`, `ChildResponse::Answers`, `ChildResponse::CancelQuestions`.
- `crates/e-server/src/shared_session/actor.rs` & `actor/reviews.rs` & `actor/tasks.rs`: routes parent and child question reviews and answers, but currently restricts Pi shared questions to single-select options and only tracks in-turn `self.review` questions.
- `crates/e-desktop/src/live/decisions.rs`: receives parent `InteractionEvent::Question` and child `ChildReview::Questions`, but formats them into plain `Item::Notice` strings telling the user to run `e -r` in a terminal.
- `crates/e-desktop/src/ui/conversation.rs`: builds the conversation bottom stack (`queue::strip`, `child_rows`, `composer` / `takeover_bar`) and renders `approval_overlay` for permission/recovery decisions.
- `crates/e-desktop/src/demo.rs` & `crates/e-desktop/src/demo.json`: offline mock driver powering `e-desktop --mock`.
- `crates/adapters/e-adapter-codex/src/interaction.rs`: already maps `item/tool/requestUserInput` and validates `isOther` on submission, but `Question` does not yet carry `allow_other`.
- `crates/adapters/e-adapter-pi/src/dispatch_worker/reverse.rs`: already maps `select`, `input`, and `editor`, but gates `input`/`editor` behind `!shared`.
- `crates/adapters/e-adapter-antigravity/src/session.rs` & `session/dispatch.rs`: currently leaves `ask_question` in `session.tools` on `end_turn`, setting `session.uncertain = true`, and reports `questions: Support::Unavailable`.

Engineering goal: Deliver a cohesive, universal question-answering experience across `e-runtime`, `e-server`, `e-desktop` (live + demo), Codex, Pi, and Antigravity, while keeping code direct and avoiding over-defensive guards, speculative abstractions, or redundant validation layers.

## 2. Overall approach

```text
Codex (in-turn RPC) --------+
Pi (in-turn RPC) -----------+--> e-runtime Question / InteractionEvent::Question
Antigravity (follow-up) ----+          |
Child tasks (ChildReview) --+          v
                              e-server shared_session Actor
                                 |                    |
                                 v                    v
                             e-desktop             e-tui (unchanged/compatible)
                      live::Decisions -> port::Event::Questions
                                 |
                                 v
                       ui::conversation::questions
                   (immediately above composer; below queue & child rows)
```

Module responsibilities:
1. **`e-runtime`**: Minimal semantic fields on `Question`, `QuestionOption`, and `InteractionEvent::Question`. No adapter-specific enums.
2. **`e-server`**:
   - Unified validation for `Action::AnswerQuestions` driven by `Question` metadata.
   - Separate lightweight `follow_up_question` slot on `Actor` for post-turn (`follow_up: true`) questions so `TurnEnd` does not clear them, and `AnswerQuestions` formats and dispatches a normal user prompt through the existing submission path.
3. **Adapters**:
   - `e-adapter-codex`: set `allow_other: q.is_other`.
   - `e-adapter-pi`: allow `input` and `editor` in shared mode.
   - `e-adapter-antigravity`: capture `ask_question` tool payload (`in_progress` -> `pending`), drop its tool ID on `end_turn` so the turn settles cleanly, and emit `InteractionEvent::Question { follow_up: true, .. }`.
4. **`e-desktop`**:
   - Separate question channel on `port` (`Event::Questions`, `Command::AnswerQuestions`, `Command::CancelQuestions`) independent of `Event::Decision` (approvals/recovery/trust).
   - Dedicated `crates/e-desktop/src/ui/conversation/questions.rs` (plus compact retained UI state on `Chat`) implementing the approved compact flat Ferra-themed design, keyboard handling, and native motion.
   - `demo.rs` + `demo.json`: interactive demo support with two top sessions for immediate visual acceptance.

## 3. APIs and data model

### 3.1 `e-runtime`
In `crates/e-runtime/src/agent/mod.rs`:
```rust
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuestionOption {
    pub label: String,
    pub description: Option<String>,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Question {
    pub id: String,
    pub question: String,
    pub header: Option<String>,
    pub options: Option<Vec<QuestionOption>>,
    pub multi_select: bool,
    #[serde(default)]
    pub allow_other: bool,
}
```
On `InteractionEvent::Question`:
```rust
Question {
    request_id: String,
    session_id: String,
    questions: Vec<Question>,
    #[serde(default)]
    follow_up: bool,
}
```
All new fields use `#[serde(default)]` to stay wire- and fixture-compatible.

### 3.2 `e-desktop` port (`crates/e-desktop/src/port.rs`)
```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionPrompt {
    pub nonce: u64,
    pub source: Option<String>, // None for main agent, Some("子任务 · <label>") for child
    pub questions: Vec<e_runtime::agent::Question>,
    pub cancellable: bool,
}
```
- `Event::Questions(Key, Option<QuestionPrompt>)`
- `Command::AnswerQuestions(Key, u64, Vec<e_runtime::QuestionAnswer>)`
- `Command::CancelQuestions(Key, u64)`

### 3.3 `e-desktop` live decisions (`crates/e-desktop/src/live/decisions.rs`)
- Store structured pending parent question (`Option<PendingQuestion>`) instead of formatted notice text.
- Remove `question_text` and `Decisions::questions()` notice injection from transcript publishing.
- Expose `publish_questions(&mut self, controller: bool) -> Option<QuestionPrompt>` selecting the active parent question first, or the first child `ChildReview::Questions` when no parent question is pending. Fence with a monotonic `question_nonce`.
- Expose `answer_questions(&self, nonce: u64, answers: Vec<QuestionAnswer>) -> Option<Action>` and `cancel_questions(&self, nonce: u64) -> Option<Action>`, producing either `Action::AnswerQuestions` / `Action::CancelQuestions` (parent) or `Action::RespondToChild` with `ChildResponse::Answers` or `ChildResponse::CancelQuestions` (child).
- `Decisions::blocked()` continues returning true while parent/child questions are pending, so sidebar/tab status shows blocked until resolved.

### 3.4 `e-desktop` chat state (`crates/e-desktop/src/desktop/chat.rs` & `ui/conversation/questions.rs`)
Keep per-chat retained question UI state in `QuestionPanelState`:
- `prompt: QuestionPrompt` (replaced when `nonce` changes; retained when identical).
- `index: usize` (`0..questions.len()` for question steps; `questions.len()` for review step when `questions.len() > 1`).
- `reviewing: bool` (when jumping back from review to edit one question).
- `collapsed: bool` (default `false`; `Esc` toggles).
- `answers: Vec<QuestionDraft>`:
  - `selected: Vec<usize>` (chosen option indices),
  - `note_open: bool`,
  - `editor: Option<Entity<TextareaState>>` (lazily created for free-text questions or when `+ 其他 / 补充说明` is opened).
- `submitting: bool` (disables double submit while in flight; cleared on `DecisionFailed` or prompt change).
- Keep a small exit-transition record (or use `effects::presence` / `Transition`) so submitting/clearing fades/collapses out cleanly without leaving dead hit targets.

### 3.5 `e-desktop` demo (`crates/e-desktop/src/demo.rs`)
Add optional field on `Fixture`:
```rust
#[derive(Deserialize)]
struct DemoQuestions {
    source: Option<String>,
    #[serde(default = "default_true")]
    cancellable: bool,
    questions: Vec<e_runtime::agent::Question>,
}
```
On `Command::Attach`, if `row.questions` is `Some(q)`, emit `Event::Questions(key, Some(QuestionPrompt { nonce: 1, source: q.source.clone(), questions: q.questions.clone(), cancellable: q.cancellable }))`.
On `Command::AnswerQuestions(key, _, answers)`:
- Format the answered questions into a clean user message (`1. <header or question>：<selected + custom>`), push `Item::submitted(msg)` + streaming `Item::Answer`, clear `row.questions`, emit `Event::Questions(key, None)`, and start the normal demo streaming reply (`self.pending.insert(i, 0)`).
On `Command::CancelQuestions(key, _)`:
- Clear `row.questions`, push a brief `Item::Notice`, emit `Event::Questions(key, None)` and `Event::State(key, row.activity())`.

## 4. Algorithms and rules

### 4.1 Layout & visual contract (`ui/conversation.rs` & `ui/conversation/questions.rs`)
In `ChatFrame::render` (`crates/e-desktop/src/ui/conversation.rs`), the bottom footer stack order MUST be:
1. `queue::strip(k, c, w, cx)`
2. `child_rows(k, c, &transcript.callbacks, w, cx)`
3. `questions::panel(k, c, width, w, cx)` — **fixed immediately above composer** (only rendered when `!c.session.observing()` and connected, or showing a quiet read-only notice if observing; never placed above queue/children)
4. `composer(k, c, deck, &self.composer, w, cx)` (or `takeover_bar` when observing)

Visual styling (faithful to the approved HTML prototype and `doco/guides/desktop-style.md`):
- Use resolved Desktop theme colors (`crate::theme::colors(cx)`) and radii (`crate::theme::radius(cx)`). No hardcoded hex colors.
- Flat on the dock background: no outer border, no card background, no drop shadow.
- Compact header row (~28-30px):
  - Quiet accent badge (`回答问题` / `Answer questions`, plus `· <source>` when from a subtask).
  - Horizontal scrollable tab strip using `SlidingHighlights` (`colors.hover` at `NAV_HOVER` for hover, `colors.active` for current tab). Each tab displays `1 <tab>` (using `question.header` if present, otherwise a short truncated fallback like `问题 1` / `Q1`), switching to `✓ <tab>` in `colors.accent` once answered. When `questions.len() > 1`, append a final `确认提交` / `Review` tab.
  - Right side: `已答 X / N` muted counter and collapse/expand button (`⌄` when expanded, `展开 ↑` when collapsed; clicking anywhere on the collapsed header bar expands it).
- Content body (scrollable, capped around `min(viewport_h * 0.42, 320px)` so transcript and composer stay comfortable):
  - Question step:
    - Heading (`text_size(14.5)` or `15.`, `font_medium`) + quiet inline mode suffix (`单选` / `Single`, `可多选` / `Multi`, or `自由输入` / `Text`).
    - For choice questions (`options` non-empty):
      - Compact rows (`py(px(5.))`, `px(px(8.))`, `rounded(radius.md)`), full-row clickable.
      - Left indicator: 14px circle (single-select) or 14px rounded square `radius.xs` (multi-select). Unselected: 1.5px border in `colors.text_muted`; selected: filled `colors.accent` with inner dot (radio) or check glyph (checkbox) in `colors.panel`.
      - Middle text: option `label` (`colors.text`), optional inline `推荐` / `Recommended` (`colors.accent`, `12px`), and optional inline `description` (`colors.text_secondary`, `12.5px`, separated by spacing) flowing naturally and wrapping cleanly on narrow widths.
      - Right shortcut hint: monospace `1`..`9` in `colors.text_muted` (omitted when pane width < 480px).
      - In-place background fade over 120ms (`effects::fade` + `interactive`): hover uses `colors.hover`, selected uses `mix(colors.panel, colors.accent, 0.14)`. Never slide a highlight across choice rows.
    - Custom / free-text input:
      - If `options` is `None` or empty: render embedded `TextareaState` directly (`bg(colors.surface)`, `rounded(radius.lg)`, `auto_grow(1, 4)`).
      - If `options` is non-empty and `allow_other` is true: show quiet `＋ 其他 / 补充说明` / `+ Other / Note` button; clicking opens and focuses the embedded `TextareaState` (stays open while text is non-empty).
  - Review step (`questions.len() > 1` and `index == questions.len()`):
    - Heading `确认你的回答` / `Review answers`.
    - Compact rows separated by subtle spacing/divider: `N. <question>`, formatted answer text (or muted `尚未回答` / `Not answered`), and right-aligned accent `修改` / `去回答` button that jumps to that question with `reviewing = true`.
- Action bar (single compact row):
  - Left/optional: quiet `取消` / `Cancel` button when `prompt.cancellable`.
  - Right: `上一步` / `返回确认` (`Back` / `Back to review`, disabled when `index == 0 && !reviewing`) and primary accent button (`Variant::Primary`):
    - Multi-question: `下一题 →` (`index + 1 < n && !reviewing`), `查看汇总 →` (`reviewing || index + 1 == n`), `提交回答 ↑` (review step, enabled when all questions answered).
    - Single-question (`n == 1`): `提交回答 ↑` directly (enabled when the question is answered).

### 4.2 Answer completeness & encoding
A question is answered when:
- Free-text (`options` empty/`None`): trimmed text is non-empty.
- Choice (`options` non-empty): at least one option selected OR (when `allow_other`) trimmed custom text is non-empty.
  - Keep selected labels and custom text separate in `QuestionAnswer`. For Codex choices with `is_other`, append custom text after the selected label in the native `answers` array, or send only the text if no label was selected.

### 4.3 Composer, focus, and keyboard rules
- While `chat.has_questions()` (active prompt & controller & connected):
  - `chat.send_blocker()` returns `Some(tr("请先完成上方问题回答", "Answer the pending questions first."))` so the send button stays disabled/dimmed and composer `Enter` will not send an ordinary prompt.
  - Composer textarea remains 100% editable for drafting; placeholder switches to `tr("可先写草稿，提交回答后再发送", "Draft a message; send after answering")` when empty.
  - Submitting or cancelling questions never clears or auto-sends the composer draft.
- Global/conversation key handling (`desktop.rs`):
  - Only active when no modal/menu/viewer/approval overlay is open and focus is NOT inside any text editor (neither composer editor nor question note editor):
    - `Escape`: toggle `collapsed` on the active chat's question panel (return handled so it does not interrupt the session).
    - When expanded:
      - Digits `1`..=`9` (no modifiers): select/toggle that 1-based choice on the current question.
      - `Enter` (no modifiers): if current question is answered (or on review step and all answered), trigger the primary Next / Review / Submit action.
  - Bottom shortcut row (`ui/hints.rs`): when the current chat has an active question panel (and no higher-priority overlay/approval), show `1–9 选择`, `Enter 下一题 / 提交`, `Esc 收起` (or `Esc 展开问题` when collapsed).

### 4.4 Motion
- Use existing `crate::motion::{SlidingHighlights, Transition}` and `crate::ui::effects::{fade, interactive, changed}` — no new animation framework.
- Honor `cx.reduce_motion()` everywhere (snap immediately to target state, request zero extra frames).
- Animate:
  1. Panel entrance and exit (opacity + subtle height/clip reveal, ~160ms).
  2. Collapse/expand transition (opacity + height transition, ~160ms; chevron rotation/fade).
  3. Navigation tab strip (`SlidingHighlights`).
  4. Choice row hover/selection wash (`effects::fade`, 120ms, in-place).
  5. Step transition when switching questions (`effects::changed`, ~140ms opacity).
- Ensure no animation frames are requested once settled, and exiting visuals are non-interactive (`occlude` / no click handlers).

### 4.5 Antigravity `ask_question` & server follow-up questions
- In `crates/adapters/e-adapter-antigravity/src/session.rs`:
  - Add a simple `PendingQuestion { id: String, questions: Vec<Question>, pending: bool }` on `Prompt`.
  - Observe `tool_call` (`status == "in_progress"`) and `tool_call_update` (`status == "pending"`) when `update["name"] == "ask_question"`.
  - Parse `update["rawInput"]["questions"]` (falling back to `update["args"]["questions"]` if `rawInput` is absent): each entry needs non-empty `question: str`; parse `options: [str]` (strip leading `(Recommended) ` or `（推荐）` to set `recommended: true`), `is_multi_select: bool`, and set `allow_other: true`, `id: format!("q{}", i + 1)`.
  - Do NOT reject harmless extra JSON fields (`_meta`, extra input keys) and do NOT string-match assistant prose against question text.
  - In `session/dispatch.rs` (`prompt_reply`): when `reason == "end_turn"` and `prompt.question` has `pending == true`:
    - Remove `question.id` from `session.tools` so `session.uncertain` is not tripped.
    - Emit `InteractionEvent::Question { request_id: question.id, session_id: session.id.clone(), questions: question.questions, follow_up: true }` before `TurnEnd`.
  - Update `capabilities().questions` in `session.rs` to `Support::Available { constraints: vec!["Native ask_question submits answers as the next user message".into()] }`.
- In `crates/e-server/src/shared_session/actor.rs`:
  - Add `follow_up_question: Option<(String, String, Vec<Question>)>` (`request_id`, `session_id`, `questions`) on `Actor`.
  - When `observe_review` sees `InteractionEvent::Question { follow_up: true, request_id, session_id, questions }`: store it in `self.follow_up_question` and broadcast `Update::Agent(AgentEvent::Interaction(...))` without registering it in `self.review` (so `TurnEnd` leaves it active). Also include it in snapshot replay (`actor/snapshot.rs`).
  - On `Action::AnswerQuestions { session_id, request_id, answers }`:
    - If it matches `self.follow_up_question`: validate answers against those questions, clear `self.follow_up_question`, broadcast `InteractionEvent::QuestionResolved { request_id, outcome: "answered".into() }`, format the answers cleanly into a prompt string, and submit it via the actor's normal prompt submission path (`submit_input` / `Action::SubmitPrompt`).
    - Otherwise: use the existing in-turn `pending_questions` + `reply_decision(AgentRequest::AnswerQuestions { .. })` path with generic `Question`-driven validation (supporting free-text when `options` is `None`/empty, multi-select when `multi_select`, and custom text when `allow_other`).
  - On `Action::CancelQuestions`: if matching `self.follow_up_question`, clear it and broadcast `QuestionResolved { outcome: "cancelled" }`.
  - Clear `self.follow_up_question` when a new ordinary prompt is accepted or the binding retires. An accepted answer goes before waiting submissions on the same binding. Do not attempt native steering when the worker's readiness capabilities do not advertise it.
  - A managed child with a post-turn question publishes the review after confirmed settlement, then uses an answer as a new prompt on the same child binding. Keep the binding's ordered batch cursor across the two owned turns.

### 4.6 Pi shared questions
- In `crates/adapters/e-adapter-pi/src/dispatch_worker/reverse.rs`:
  - Allow `matches!(request.method.as_str(), "input" | "editor")` in shared mode too (remove `!shared &&` at line 172).
- Remove the Pi-specific `if self.backend == BackendId::Pi` restriction in `crates/e-server/src/shared_session/actor.rs` so `select`, `input`, and `editor` all pass the generic `Question`-driven validation.

## 5. Fixed decisions and discretion

### Fixed decisions
- **Anti-over-defense rule**: Keep implementations concise, direct, and idiomatic. Do not add speculative fallbacks, duplicate validation layers, or overly brittle wire checks.
- **Stacking order**: Question panel is fixed directly above the composer; queue strip and child rows always appear above it.
- **Visual design**: Borderless, flat on the dock surface, theme-driven (Ferra tokens), compact rows with inline descriptions, matching the user-approved prototype.
- **Composer behavior**: Always visible and editable for drafting while questions are active; ordinary sending is disabled; submitting answers keeps the draft untouched without auto-sending.
- **Approval separation**: Permission approvals and user questions remain independent; Full access never auto-answers questions.
- **Demo integration**: Include interactive question scenarios in `e-desktop --mock` (`demo.rs` + `demo.json`) for visual acceptance.
- **Change lifecycle**: Keep `desktop-question-panel` active until the user completes visual acceptance in the launched desktop demo.

### Local discretion
- Exact pixel paddings, font sizes, and transition durations within `desktop-style.md` bounds.
- Helper decomposition inside `crates/e-desktop/src/ui/conversation/questions.rs` and answer-formatting phrasing for Antigravity follow-up prompts.
- Unit test factoring for scoped tests.

### Blocking open questions
- None.

## 6. Verification and documentation impact

### Automated verification
- `cargo check -p e-runtime -p e-adapter-codex -p e-adapter-pi -p e-adapter-antigravity -p e-server -p e-desktop`
- Scoped unit/integration tests:
  - `cargo test -p e-adapter-antigravity` and `cargo test -p e-agent --test antigravity_native` (scoped to `ask_question` settlement & event emission)
  - `cargo test -p e-adapter-codex` (question `allow_other` & answer encoding)
  - `cargo test -p e-adapter-pi` (shared `input`/`editor`/`select` question handling)
  - `cargo test -p e-server` (scoped question routing & follow-up question tests)
  - `cargo test -p e-desktop` (scoped question state / decisions / demo tests)
- `cargo build -p e-desktop` so the user can immediately launch `e-desktop --mock` for visual acceptance.

### Current documentation impact
- `doco/specs/runtime-and-adapters.md`: Update Antigravity section for `ask_question` post-turn question handoff and Pi shared question methods (`select`, `input`, `editor`).
- `doco/specs/interaction-and-sessions.md`: Document Desktop inline question panel behavior, composer draft preservation, and keyboard shortcuts.
- `doco/specs/presentation.md`: Document Desktop question panel position immediately above the composer and below queue/child strips.
- `doco/architecture.md`: No crate-boundary changes needed (check during verification if any prose mentions Desktop lacking question UI).
