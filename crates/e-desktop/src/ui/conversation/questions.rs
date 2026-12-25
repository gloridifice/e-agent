use super::*;
use crate::{motion::SlidingHighlights, port::QuestionPrompt};
use e_runtime::{
    QuestionAnswer,
    agent::{Question, QuestionOption},
};
use std::{cell::Cell, rc::Rc};
use yummy_gpui::kit::component::input::TextareaState;

const PANEL_MS: f32 = 160.;

#[derive(Clone, Default)]
struct Draft {
    selected: Vec<usize>,
    editor: Option<Entity<TextareaState>>,
    note_open: bool,
}

impl Draft {
    fn text(&self, cx: &App) -> String {
        self.editor.as_ref().map_or_else(String::new, |editor| {
            editor.read(cx).value().trim().to_owned()
        })
    }

    fn answered(&self, cx: &App) -> bool {
        !self.selected.is_empty() || !self.text(cx).is_empty()
    }

    fn answer(&self, question: &Question, cx: &App) -> QuestionAnswer {
        let text = self.text(cx);
        QuestionAnswer {
            id: question.id.clone(),
            selected: self
                .selected
                .iter()
                .map(|&i| options(question)[i].label.clone())
                .collect(),
            custom: (!text.is_empty()).then_some(text),
        }
    }
}

#[derive(Clone)]
pub(crate) struct QuestionPanel {
    prompt: Rc<QuestionPrompt>,
    drafts: Vec<Draft>,
    index: usize,
    reviewing: bool,
    pub(crate) collapsed: bool,
    submitting: bool,
    error: Option<String>,
    tabs: ScrollHandle,
    body: ScrollHandle,
    height: Rc<Cell<Pixels>>,
    body_height: Rc<Cell<Pixels>>,
}

fn options(question: &Question) -> &[QuestionOption] {
    question.options.as_deref().unwrap_or_default()
}

fn editor(w: &mut Window, cx: &mut Cx) -> Entity<TextareaState> {
    let field = cx.new(|cx| {
        TextareaState::new(w, cx)
            .auto_grow(1, 4)
            .submit_on_enter(false)
    });
    cx.observe(&field, |_, _, cx| cx.notify()).detach();
    field
}

impl QuestionPanel {
    pub(crate) fn new(prompt: QuestionPrompt, w: &mut Window, cx: &mut Cx) -> Self {
        let drafts = prompt
            .questions
            .iter()
            .map(|question| Draft {
                editor: options(question).is_empty().then(|| editor(w, cx)),
                ..Draft::default()
            })
            .collect();
        Self {
            prompt: Rc::new(prompt),
            drafts,
            index: 0,
            reviewing: false,
            collapsed: false,
            submitting: false,
            error: None,
            tabs: ScrollHandle::new(),
            body: ScrollHandle::new(),
            height: Default::default(),
            body_height: Default::default(),
        }
    }

    pub(crate) fn nonce(&self) -> u64 {
        self.prompt.nonce
    }

    pub(crate) fn refresh(&mut self, prompt: QuestionPrompt) {
        let reopened = *self.prompt == prompt;
        self.prompt = Rc::new(prompt);
        if reopened {
            self.submitting = false;
        }
    }

    pub(crate) fn failed(&mut self, nonce: u64, error: String) {
        if nonce == self.nonce() {
            self.submitting = false;
            self.error = Some(error);
        }
    }

    pub(crate) fn has_options(&self) -> bool {
        self.prompt
            .questions
            .get(self.index)
            .is_some_and(|q| !options(q).is_empty())
    }

    fn complete(&self, cx: &App) -> bool {
        self.drafts.iter().all(|draft| draft.answered(cx))
    }

    fn review(&self) -> bool {
        self.index == self.drafts.len()
    }

    fn jump(&mut self, index: usize, reviewing: bool) {
        self.index = index;
        self.reviewing = reviewing;
        self.body.set_offset(point(px(0.), px(0.)));
        self.tabs.scroll_to_item(index);
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Toggle,
    Jump(usize, bool),
    Pick(usize),
    Note,
    Primary,
    Cancel,
}

impl Desktop {
    pub(in crate::ui) fn question_key(
        &mut self,
        key: &str,
        held: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        use component::WindowExt as _;
        let k = self.current;
        let Some(chat) = self.chats.get(&k).filter(|chat| chat.has_questions()) else {
            return false;
        };
        if chat.panels.full || chat.session.decision.is_some() || w.focused_input(cx).is_some() {
            return false;
        }
        let panel = chat.questions.as_ref().unwrap();
        let edit = match key {
            "escape" => Edit::Toggle,
            _ if panel.collapsed => return false,
            "enter" => Edit::Primary,
            _ => {
                let [digit @ b'1'..=b'9'] = key.as_bytes() else {
                    return false;
                };
                let index = usize::from(*digit - b'1');
                if !panel
                    .prompt
                    .questions
                    .get(panel.index)
                    .is_some_and(|q| index < options(q).len())
                {
                    return false;
                }
                Edit::Pick(index)
            }
        };
        if !held {
            self.edit_questions(k, panel.nonce(), edit, w, cx);
        }
        true
    }

    fn edit_questions(&mut self, k: Key, nonce: u64, edit: Edit, w: &mut Window, cx: &mut Cx) {
        let Some(chat) = self
            .chats
            .get_mut(&k)
            .filter(|chat| chat.has_questions() && chat.session.decision.is_none())
        else {
            return;
        };
        let panel = chat.questions.as_mut().unwrap();
        if panel.nonce() != nonce || (panel.submitting && !matches!(edit, Edit::Toggle)) {
            return;
        }
        let mut command = None;
        let mut focus = None;
        let index = panel.index;
        let count = panel.drafts.len();
        match edit {
            Edit::Toggle => panel.collapsed = !panel.collapsed,
            Edit::Jump(index, reviewing) => panel.jump(index, reviewing),
            Edit::Pick(option) => {
                let selected = &mut panel.drafts[index].selected;
                if let Some(i) = selected.iter().position(|i| *i == option) {
                    if panel.prompt.questions[index].multi_select {
                        selected.remove(i);
                    }
                } else {
                    if !panel.prompt.questions[index].multi_select {
                        selected.clear();
                    }
                    selected.push(option);
                    selected.sort_unstable();
                }
            }
            Edit::Note => {
                let draft = &mut panel.drafts[index];
                if !draft.text(cx).is_empty() {
                    return;
                }
                draft.note_open = !draft.note_open;
                if draft.note_open {
                    focus = Some(draft.editor.get_or_insert_with(|| editor(w, cx)).clone());
                }
            }
            Edit::Primary => {
                if panel.review() || count == 1 {
                    if panel.complete(cx) {
                        command = Some(Command::AnswerQuestions(
                            k,
                            nonce,
                            panel
                                .prompt
                                .questions
                                .iter()
                                .zip(&panel.drafts)
                                .map(|(question, draft)| draft.answer(question, cx))
                                .collect(),
                        ));
                    }
                } else if panel.drafts[index].answered(cx) {
                    panel.jump(if panel.reviewing { count } else { index + 1 }, false);
                }
            }
            Edit::Cancel => command = Some(Command::CancelQuestions(k, nonce)),
        }
        if let Some(list) = &chat.viewport.list {
            let footer = chat.transcript.rows.len();
            list.remeasure_items(footer..footer + 1);
        }
        if let Some(editor) = focus {
            cx.focus_view(&editor, w);
        } else {
            w.focus(&self.focus, cx);
        }
        if let Some(command) = command {
            panel.error = None;
            panel.submitting = true;
            self.dispatch(command);
        }
        cx.notify();
    }
}

fn on_edit(
    k: Key,
    state: &QuestionPanel,
    edit: Edit,
    cx: &Cx,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let nonce = state.nonce();
    click(cx, move |s, w, cx| s.edit_questions(k, nonce, edit, w, cx))
}

fn clipped(content: Div, height: &Rc<Cell<Pixels>>, opacity: f32) -> Div {
    let measured = height.clone();
    let height = height.get();
    div()
        .overflow_hidden()
        .flex_shrink_0()
        .opacity(opacity)
        .when(opacity < 1., |clip| clip.max_h(height * opacity))
        .child(
            content.relative().flex_shrink_0().child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        if measured.replace(bounds.size.height) != bounds.size.height
                            && opacity < 1.
                        {
                            w.request_animation_frame();
                        }
                    },
                )
                .absolute()
                .inset_0(),
            ),
        )
}

pub(super) fn panel(k: Key, c: &Chat, pane: Size<f32>, w: &mut Window, cx: &mut Cx) -> Option<Div> {
    let live = c.questions.as_ref().filter(|_| c.has_questions()).cloned();
    let (state, opacity, active) = effects::presence(("question-panel", k), live, PANEL_MS, w, cx)?;
    let cap = (pane.height * 0.42).min(320.);
    Some(
        w.with_element_namespace(format!("questions-{k}-{}", state.nonce()), |w| {
            let reveal = effects::fade("question-body", !state.collapsed, PANEL_MS, w, cx);
            let controls = active && !state.submitting;
            let mut content = column()
                .w_full()
                .gap(px(3.))
                .child(header(k, &state, active, w, cx));
            if reveal > 0. || !state.collapsed {
                let interactive = controls && !state.collapsed;
                let alpha = effects::changed("question-step", state.index, 140., w, cx);
                let body = column()
                    .w_full()
                    .gap(px(4.))
                    .child(
                        column()
                            .id("question-body-scroll")
                            .track_scroll(&state.body)
                            .w_full()
                            .max_h(px(cap))
                            .overflow_y_scroll()
                            .opacity(0.68 + 0.32 * alpha)
                            .child(if state.review() {
                                review(k, &state, interactive, w, cx)
                            } else {
                                question(k, &state, interactive, pane.width, w, cx)
                            }),
                    )
                    .children(state.error.as_ref().map(|error| {
                        div()
                            .text_color(rgb(crate::theme::colors(cx).error))
                            .child(error.clone())
                    }))
                    .child(actions(k, &state, interactive, w, cx));
                content = content.child(clipped(body, &state.body_height, reveal));
            }
            clipped(content, &state.height, opacity)
        }),
    )
}

fn header(
    k: Key,
    state: &QuestionPanel,
    active: bool,
    w: &mut Window,
    cx: &mut Cx,
) -> impl IntoElement + use<> {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let n = state.drafts.len();
    let answered: Vec<_> = state
        .drafts
        .iter()
        .map(|draft| draft.answered(cx))
        .collect();
    let count = answered.iter().filter(|&&answered| answered).count();
    let title = tr("回答问题", "Answer questions");
    let title = state
        .prompt
        .source
        .as_ref()
        .map_or_else(|| title.to_owned(), |source| format!("{title} · {source}"));
    let expand = tr("展开 ↑", "Expand ↑");
    let disclosure = effects::changed("question-disclosure-label", state.collapsed, 120., w, cx);
    let mut head = row()
        .id("question-header")
        .w_full()
        .h(px(28.))
        .gap(px(6.))
        .text_size(type_size(12.))
        .child(
            div()
                .min_w_0()
                .max_w(rems(12.))
                .truncate()
                .rounded(px(radius.sm.into()))
                .px(px(6.))
                .py(px(2.))
                .bg(mix(colors.panel, colors.accent, 0.1))
                .text_color(rgb(colors.accent))
                .child(title),
        );
    if !state.collapsed && active {
        let tabs = SlidingHighlights::new("question-tabs-highlight", Some(state.index), w);
        let scroll = state.tabs.clone();
        let mut list = row()
            .id("question-tabs")
            .w_full()
            .min_w_0()
            .gap(px(2.))
            .overflow_x_scroll()
            .track_scroll(&state.tabs)
            .on_scroll(move |e: &ScrollEvent, _, cx| {
                let delta = e.delta.pixel_delta(px(24.));
                if delta.x == px(0.) && delta.y != px(0.) && scroll.max_offset().x > px(0.) {
                    let mut offset = scroll.offset();
                    offset.x = (offset.x + delta.y).clamp(-scroll.max_offset().x, px(0.));
                    scroll.set_offset(offset);
                    cx.stop_propagation();
                }
            });
        let labels = state
            .prompt
            .questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let fallback = || format!("{}{}", tr("问题 ", "Q"), i + 1);
                let label = q
                    .header
                    .as_ref()
                    .filter(|s| !s.trim().is_empty())
                    .cloned()
                    .unwrap_or_else(fallback);
                let marker = if answered[i] {
                    "✓".into()
                } else {
                    (i + 1).to_string()
                };
                (format!("{marker} {label}"), answered[i])
            })
            .chain((n > 1).then(|| (tr("确认提交", "Review").into(), false)));
        for (i, (label, answered)) in labels.enumerate() {
            list = list.child(
                tabs.item(i, row().id(("question-tab", i)))
                    .flex_none()
                    .max_w(rems(10.))
                    .h(px(25.))
                    .px(px(7.))
                    .cursor_pointer()
                    .aria_label(label.clone())
                    .child(div().truncate().child(label))
                    .text_color(rgb(if answered {
                        colors.accent
                    } else {
                        colors.text_secondary
                    }))
                    .on_click(on_edit(k, state, Edit::Jump(i, false), cx)),
            );
        }
        head = head.child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .child(tabs.paint(
                    rgb(colors.hover).opacity(NAV_HOVER),
                    rgb(colors.active),
                    px(radius.sm.into()),
                    Some(state.tabs.clone()),
                    true,
                ))
                .child(list),
        );
    } else {
        head = head.child(div().flex_1());
    }
    head.child(
        div()
            .flex_none()
            .text_color(rgb(colors.text_muted))
            .child(format!("{} {count} / {n}", tr("已答", "Answered"))),
    )
    .when(active && state.collapsed, |head| {
        head.cursor_pointer()
            .on_click(on_edit(k, state, Edit::Toggle, cx))
    })
    .child(
        ghost_button(w, cx, "question-disclosure")
            .flex_none()
            .aria_label(if state.collapsed {
                expand
            } else {
                tr("收起问题", "Collapse questions")
            })
            .child(
                div()
                    .opacity(0.65 + 0.35 * disclosure)
                    .child(if state.collapsed { expand } else { "⌄" }),
            )
            .when(active && !state.collapsed, |button| {
                button.on_click(on_edit(k, state, Edit::Toggle, cx))
            }),
    )
}

fn question(
    k: Key,
    state: &QuestionPanel,
    active: bool,
    width: f32,
    w: &mut Window,
    cx: &mut Cx,
) -> Div {
    let q = &state.prompt.questions[state.index];
    let draft = &state.drafts[state.index];
    let options = options(q);
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let mode = if options.is_empty() {
        tr("自由输入", "Text")
    } else if q.multi_select {
        tr("可多选", "Multi-select")
    } else {
        tr("单选", "Single choice")
    };
    let mut body = column().w_full().gap(px(2.)).child(
        row()
            .items_baseline()
            .gap(px(8.))
            .py(px(4.))
            .child(
                div()
                    .min_w_0()
                    .text_size(type_size(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(colors.text))
                    .child(q.question.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(type_size(12.))
                    .text_color(rgb(colors.text_muted))
                    .child(mode),
            ),
    );
    for (i, option) in options.iter().enumerate() {
        let selected = draft.selected.contains(&i);
        let id: ElementId = format!("question-option-{}-{i}", state.index).into();
        let (over, hover) = effects::hover_state(&id, w);
        let hover_fade = effects::fade(("question-option-hover", i), over && active, 120., w, cx);
        let selected_fade = effects::fade(("question-option-selected", i), selected, 120., w, cx);
        let fill = rgb(colors.hover)
            .opacity(hover_fade)
            .blend(mix(colors.panel, colors.accent, 0.14).opacity(selected_fade));
        let mark = row()
            .size(px(14.))
            .flex_none()
            .justify_center()
            .mt(px(2.))
            .rounded(if q.multi_select {
                px(radius.xs.into())
            } else {
                px(7.)
            })
            .border(px(1.5))
            .border_color(rgb(if selected {
                colors.accent
            } else {
                colors.text_muted
            }))
            .when(selected, |mark| {
                mark.bg(rgb(colors.accent))
                    .text_color(rgb(colors.panel))
                    .child(if q.multi_select {
                        glyph(Glyph::Check, 10.).into_any_element()
                    } else {
                        div()
                            .size(px(5.))
                            .rounded_full()
                            .bg(rgb(colors.panel))
                            .into_any_element()
                    })
            });
        body = body.child(
            row()
                .id(id)
                .items_start()
                .gap(px(8.))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(radius.md.into()))
                .bg(fill)
                .child(mark)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(colors.text))
                        .child(option_text(option, cx)),
                )
                .when(width >= 480. && i < 9, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .font(mono_font(cx))
                            .text_size(mono(cx, 12.))
                            .text_color(rgb(colors.text_muted))
                            .child((i + 1).to_string()),
                    )
                })
                .when(active, |row| {
                    row.cursor_pointer().on_hover(hover).on_click(on_edit(
                        k,
                        state,
                        Edit::Pick(i),
                        cx,
                    ))
                }),
        );
    }
    let note = draft.text(cx);
    if !options.is_empty() && q.allow_other {
        body = body.child(
            row().child(
                ghost_button(w, cx, "question-note")
                    .child(if draft.note_open {
                        tr("− 其他 / 补充说明", "− Other / Note")
                    } else {
                        tr("＋ 其他 / 补充说明", "+ Other / Note")
                    })
                    .when(active && note.is_empty(), |button| {
                        button.on_click(on_edit(k, state, Edit::Note, cx))
                    }),
            ),
        );
    }
    if (options.is_empty() || draft.note_open)
        && let Some(editor) = &draft.editor
    {
        let frame = div()
            .w_full()
            .my(px(3.))
            .rounded(px(radius.lg.into()))
            .bg(rgb(colors.surface));
        let placeholder = if options.is_empty() {
            tr("输入你的回答", "Type your answer")
        } else {
            tr("输入其他答案或说明", "Type another answer or a note")
        };
        body = body.child(if active {
            hinted_textarea(frame, editor, placeholder, InputSize::Small, cx, |field| {
                field.context_menu(menus::text_context(cx, editor.clone()))
            })
        } else {
            frame.px(px(8.)).py(px(4.)).child(if note.is_empty() {
                placeholder.to_owned()
            } else {
                note
            })
        });
    }
    body
}

fn option_text(option: &QuestionOption, cx: &App) -> StyledText {
    let colors = crate::theme::colors(cx);
    let mut text = option.label.clone();
    let mut styles = Vec::new();
    if option.recommended {
        let start = text.len();
        text.push_str(tr("  推荐", "  Recommended"));
        styles.push((
            start..text.len(),
            HighlightStyle {
                color: Some(rgb(colors.accent).into()),
                ..Default::default()
            },
        ));
    }
    if let Some(description) = option.description.as_ref().filter(|s| !s.is_empty()) {
        let start = text.len();
        text.push_str("  ");
        text.push_str(description);
        styles.push((
            start..text.len(),
            HighlightStyle {
                color: Some(rgb(colors.text_secondary).into()),
                ..Default::default()
            },
        ));
    }
    StyledText::new(text).with_highlights(styles)
}

fn review(k: Key, state: &QuestionPanel, active: bool, w: &mut Window, cx: &mut Cx) -> Div {
    let colors = crate::theme::colors(cx);
    let mut view = column().w_full().gap(px(3.)).child(
        div()
            .py(px(4.))
            .text_size(type_size(15.))
            .font_weight(FontWeight::MEDIUM)
            .child(tr("确认你的回答", "Review your answers")),
    );
    for (i, (question, draft)) in state.prompt.questions.iter().zip(&state.drafts).enumerate() {
        let answer = draft.answer(question, cx);
        let answered = !answer.selected.is_empty() || answer.custom.is_some();
        let summary = answer
            .selected
            .into_iter()
            .chain(answer.custom)
            .collect::<Vec<_>>()
            .join(tr("；", "; "));
        view = view.child(
            row()
                .gap(px(8.))
                .py(px(2.))
                .justify_between()
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .child(format!("{}. {}", i + 1, question.question))
                        .child(
                            div()
                                .text_color(rgb(if answered {
                                    colors.text_secondary
                                } else {
                                    colors.text_muted
                                }))
                                .child(if answered {
                                    summary
                                } else {
                                    tr("尚未回答", "Not answered").into()
                                }),
                        ),
                )
                .child(
                    ghost_button(w, cx, ("edit-question", i))
                        .text_color(rgb(colors.accent))
                        .child(if answered {
                            tr("修改", "Edit")
                        } else {
                            tr("去回答", "Answer")
                        })
                        .when(active, |button| {
                            button.on_click(on_edit(k, state, Edit::Jump(i, true), cx))
                        }),
                ),
        );
    }
    view
}

fn actions(k: Key, state: &QuestionPanel, active: bool, w: &mut Window, cx: &mut Cx) -> Div {
    let n = state.drafts.len();
    let submitting = state.review() || n == 1;
    let enabled = active
        && if submitting {
            state.complete(cx)
        } else {
            state.drafts[state.index].answered(cx)
        };
    let label = if state.submitting {
        tr("正在处理…", "Sending…")
    } else if submitting {
        tr("提交回答 ↑", "Submit answers ↑")
    } else if state.reviewing || state.index + 1 == n {
        tr("查看汇总 →", "Review answers →")
    } else {
        tr("下一题 →", "Next question →")
    };
    row()
        .w_full()
        .gap(px(6.))
        .when(state.prompt.cancellable, |row| {
            row.child(
                ghost_button(w, cx, "cancel-questions")
                    .child(tr("取消", "Cancel"))
                    .when(active, |button| {
                        button.on_click(on_edit(k, state, Edit::Cancel, cx))
                    }),
            )
        })
        .child(div().flex_1())
        .when(n > 1, |row| {
            let back = active && (state.index > 0 || state.reviewing);
            row.child(
                ghost_button(w, cx, "previous-question")
                    .child(if state.reviewing {
                        tr("返回确认", "Back to review")
                    } else {
                        tr("上一步", "Back")
                    })
                    .opacity(if back { 1. } else { 0.45 })
                    .when(back, |button| {
                        button.on_click(on_edit(
                            k,
                            state,
                            Edit::Jump(
                                if state.reviewing {
                                    n
                                } else {
                                    state.index.saturating_sub(1)
                                },
                                false,
                            ),
                            cx,
                        ))
                    }),
            )
        })
        .child(
            sized_button(
                w,
                cx,
                "submit-question",
                Variant::Primary,
                ControlSize::Compact,
            )
            .child(label)
            .opacity(if enabled { 1. } else { 0.45 })
            .when(enabled, |button| {
                button.on_click(on_edit(k, state, Edit::Primary, cx))
            }),
        )
}
