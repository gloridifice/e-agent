use e_native_ui::Glyph;
use e_native_ui::components::copy as controls;
use e_native_ui::content::code::{self, foldable_file, tool_parts};
use e_runtime::{
    shared_session::{BtwExchange, BtwState},
    tool_observation::PROTECTED_DETAIL,
};
mod compact;
pub(crate) use compact::example as compact_example;
mod step;
pub(crate) use step::StepKind;
mod failure;
mod file_label;
mod indicator;
pub(crate) use indicator::AnimationClock;
use indicator::{MessageIndicator, Symbol, WorkingIndicator};
use rows::{Activity, MessageKind};
pub(crate) mod links;
mod reveal;
mod rich;
mod rows;
pub use rows::{Fold, Row, rows};
mod send;
mod status;
mod sweep;
pub(crate) use reveal::Reveal;
pub(crate) use rich::{MarkdownWorkspace, ReplyBlocks, reveal_line};
pub(crate) use send::BubbleFrame;
pub(crate) use send::SendFlight;
use sweep::Sweep;

use std::{borrow::Cow, path::Path, rc::Rc, sync::Arc, time::Duration};

use yummy_gpui::kit::{
    base::ElementExt,
    component::{Icon, Sizable, h_flex, v_flex},
    prelude::FluentBuilder,
    *,
};

use crate::i18n::tr;
use crate::port::{
    Item, Section, Snapshot, ToolDetail,
    transcript::{Index, Source},
};
use e_native_ui::components::{
    glyph,
    motion::{entrance, fade, hover_state},
    surface::Surface,
};

type Preview = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;
use crate::typography::{mono, mono_font, text as type_size};

pub(crate) fn install(cx: &mut App) {
    cx.set_global(controls::CopyText::clipboard());
    cx.set_global(e_native_ui::content::Labels {
        code: || tr("代码", "Code"),
        copy_code: || tr("复制代码", "Copy code"),
        copy_table: || tr("复制表格", "Copy table"),
        copy_formula: || tr("复制公式", "Copy formula"),
        copy_chart: || tr("复制图表源码", "Copy chart source"),
        copy_mermaid: || tr("复制 Mermaid 源码", "Copy Mermaid source"),
        truncated: || {
            tr(
                "预览已截断，复制可获取完整原文",
                "Preview truncated. Copy to get the full text.",
            )
        },
        image_unavailable: || tr("未加载图片", "Image not loaded"),
    });
}

pub fn auto_preview(item: &Item) -> bool {
    match item {
        Item::Tool { .. } => true,
        Item::Thinking(thought) => !thought.text.trim().is_empty(),
        _ => false,
    }
}

pub fn previewable(item: &Item) -> bool {
    matches!(item, Item::Skill { .. }) || auto_preview(item)
}

pub fn title(item: &Item, cx: &App) -> AnyElement {
    match item {
        Item::BotDispatch(_) => tr("会话", "Session"),
        Item::Btw(_) | Item::User(_) => tr("用户消息", "User message"),
        Item::Skill { .. } => tr("技能调用", "Skill invocation"),
        Item::Answer(_) => tr("助手回复", "Assistant reply"),
        Item::Thinking(_) => tr("思考过程", "Thinking"),
        Item::Notice(_)
        | Item::CallbackSilent
        | Item::Progress(_)
        | Item::Status(_)
        | Item::TurnOutcome(_) => tr("提示", "Notice"),
        Item::Failure { .. } => tr("错误", "Error"),
        Item::ChildResult { watch: true, .. } => tr("会话等待", "Session watch"),
        Item::ChildResult { .. } => tr("子任务", "Subtask"),
        Item::Tool { label, .. } => {
            let title = &label[..label.floor_char_boundary(512)];
            let localized;
            let title = if title.contains(PROTECTED_DETAIL) {
                localized = title.replace(PROTECTED_DETAIL, tr("(敏感信息保护)", PROTECTED_DETAIL));
                &localized
            } else {
                title
            };
            return code::heading(title, crate::theme::is_light(cx)).into_any_element();
        }
    }
    .into_any_element()
}

pub fn text(item: &Item) -> &str {
    match item {
        Item::Btw(BtwExchange { question: s, .. })
        | Item::User(s)
        | Item::Answer(crate::port::Answer { text: s, .. })
        | Item::Thinking(crate::port::Thought { text: s, .. })
        | Item::Notice(s)
        | Item::Failure { text: s, .. }
        | Item::Progress(s)
        | Item::TurnOutcome(s) => s,
        Item::BotDispatch(link) => &link.title,
        Item::CallbackSilent => tr(
            "模型已收到回调，模型认为无需进一步操作",
            "The model received the callback and decided no further action was needed.",
        ),
        Item::Skill { original, .. } => original,
        Item::ChildResult { summary, .. } => summary,
        Item::Status(s) => &s.reason,
        Item::Tool { detail, .. } => &detail.raw,
    }
}

fn shared_body(id: impl Into<ElementId>, text: &str, window: &mut Window) -> SharedString {
    window.with_global_id(id.into(), |id, window| {
        window.with_element_state(id, |previous: Option<SharedString>, _| {
            let body = previous
                .filter(|body| body.as_str() == text)
                .unwrap_or_else(|| text.to_owned().into());
            (body.clone(), body)
        })
    })
}

fn target(index: usize, preview: &Preview) -> Stateful<Div> {
    let preview = preview.clone();
    div()
        .id(("inspect", index))
        .cursor_pointer()
        .on_click(move |ev, window, cx| preview(index, ev.click_count() >= 2, window, cx))
}

use e_native_ui::content::activity::{self, marker_inset, skill_identity};
pub(crate) use e_native_ui::content::activity::{ACTIVITY_HEIGHT, ACTIVITY_PADDING, activity_icon};
use e_runtime::shared_session::ToolStatus;

pub(crate) fn activity_text_inset(cx: &App) -> Pixels {
    marker_inset(cx) + px(ACTIVITY_PADDING)
}

fn activity_marker(indicator: impl MessageIndicator, clock: &AnimationClock, cx: &App) -> Div {
    activity_icon(div().flex_none().child(indicator.render(clock, cx)), cx)
}

fn progress(label: impl Into<SharedString>, clock: &AnimationClock, cx: &App) -> Div {
    h_flex()
        .pl(px(ACTIVITY_PADDING))
        .font(mono_font(cx))
        .text_size(mono(cx, 13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT))
        .text_color(rgb(crate::theme::colors(cx).activity_detail))
        .child(activity_marker(WorkingIndicator, clock, cx))
        .child(Sweep::new(true, clock, cx).text(label))
}

pub(crate) fn responding(
    chat: &crate::desktop::Chat,
    clock: &AnimationClock,
    cx: &App,
) -> (Pixels, Div) {
    use e_runtime::agent::progress::Phase;
    let gap = MessageKind::Activity(Activity::Responding).gap_after(chat.transcript.rows.last());
    let line = match chat.session.model_progress {
        Some(p) => {
            let zh = match p.phase {
                Phase::Waiting => "等待模型回复",
                Phase::Thinking => "思考中",
                Phase::PreparingTool => "准备工具调用",
                Phase::Retrying => "正在重试",
                Phase::Quiet => "未收到新进展",
            };
            let phase = tr(zh, p.phase.label());
            if p.seconds == 0 {
                progress(format!("{phase}…"), clock, cx)
            } else {
                progress(phase, clock, cx).child(format!(" · {}s", p.seconds))
            }
        }
        None => progress(tr("响应中...", "Responding..."), clock, cx),
    };
    (px(gap), line)
}

fn tool_label_parts(label: &str) -> (&str, Cow<'_, str>) {
    let (verb, arg) = tool_parts(label);
    let arg = if let Some(status) = arg.strip_prefix(PROTECTED_DETAIL) {
        format!("{}{status}", tr("(敏感信息保护)", PROTECTED_DETAIL)).into()
    } else {
        arg.into()
    };
    (verb, arg)
}

fn tool_skill<'a>(detail: &'a ToolDetail, cwd: &'a Path) -> Option<(&'a str, Option<String>)> {
    let name = detail.skill_read.as_deref()?;
    let name = if name.is_empty() {
        cwd.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("SKILL.md")
    } else {
        name
    };
    let path = match &detail.result {
        Section::Source { path, .. } => Some(e_runtime::agent::tool::workspace_relative_path(
            path,
            cwd.to_str(),
        )),
        _ => None,
    };
    Some((name, path))
}

fn elapsed(duration: Duration, cx: &App) -> Div {
    activity::elapsed(
        e_runtime::format_duration_ms(duration.as_millis() as u64),
        cx,
    )
}

fn activity_row(
    frame: &TranscriptFrame,
    row: &Row,
    width: Pixels,
    chat: &crate::desktop::Chat,
    preview: &Preview,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let nested = row.detail();
    let range = &row.items;
    let first = range.start;
    let items = &chat.transcript.items[range.clone()];
    let reveal = &frame.reveal;
    let clock = &frame.clock;
    let selected = (chat.panels.active == crate::desktop::PanelTab::Preview)
        .then_some(chat.preview.selected)
        .flatten();
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    // Hang the first target's marker in the gutter, keeping it inside the click area.
    let indent = if items.len() > 1 {
        marker_inset(cx)
    } else {
        px(0.)
    };
    let mut row = activity::line(indent, cx).when(nested, |el| {
        el.ml(marker_inset(cx))
            .pr(px(ACTIVITY_PADDING))
            .text_size(compact::detail_size(cx))
    });
    let working = |item: &Item| {
        matches!(item, Item::Tool { timing, .. } if timing.active()) || item.is_streaming_thought()
    };
    let active = items.iter().any(working);
    let failed = items.iter().any(|item| {
        matches!(item, Item::Tool { detail, .. } if detail.facts.status == ToolStatus::Failed)
    });
    let duration = match items {
        [
            Item::Tool {
                label,
                timing,
                detail,
                ..
            },
        ] if (nested && active) || (detail.skill_read.is_none() && !foldable_file(label)) => {
            timing.elapsed_at(clock.now)
        }
        [Item::Thinking(thought)] => thought.timing.elapsed_at(clock.now),
        _ => None,
    };
    for (offset, item) in items.iter().enumerate() {
        let index = chat.transcript.index.token(first + offset);
        let skill = match item {
            Item::Tool { detail, .. } => tool_skill(detail, &chat.session.info.cwd),
            _ => None,
        };
        let excerpt;
        let (verb, arg) = match item {
            Item::Thinking(thought) => {
                excerpt = window.with_element_namespace(("thinking", reveal.key), |window| {
                    rich::thinking_excerpt(&thought.text, index, window)
                });
                let label = if active && !nested {
                    tr("思考中", "Thinking")
                } else {
                    tr("思考", "Thinking")
                };
                (label, Cow::Borrowed(excerpt.as_ref()))
            }
            Item::Tool { label, .. } => tool_label_parts(label),
            _ => continue,
        };
        let arg = arg.as_ref();
        let thinking = matches!(item, Item::Thinking(_));
        let operand = if items.len() > 1 {
            arg.rsplit(['/', '\\']).next().unwrap_or(arg)
        } else {
            arg
        };
        let tooltip = if thinking || arg.is_empty() {
            verb.to_owned()
        } else {
            format!("{verb} {arg}")
        };
        let emphasis = if selected == Some(index) || (nested && active) {
            1.
        } else {
            reveal.ink(index)
        };
        let ink = |base, bright| rgb(base).blend(rgb(bright).opacity(emphasis));
        let detail_color = if nested && failed {
            rgb(colors.error)
        } else {
            ink(colors.activity_detail, colors.message_secondary)
        };
        let text_color = ink(colors.activity, colors.message);
        let separator = offset + 1 < items.len();
        let target = reveal
            .activity
            .item(index, target(index, preview))
            .when(thinking, |item| item.w_full())
            .when(duration.is_some() || nested, |item| item.flex_1())
            .flex()
            .items_center()
            .min_w_0()
            .max_w_full()
            .min_h(mono(cx, ACTIVITY_HEIGHT))
            .rounded(px(radius.sm.into()))
            .px(px(ACTIVITY_PADDING))
            .text_color(text_color)
            .tooltip(e_native_ui::components::tooltip(tooltip))
            .when(offset == 0 && !nested, |this| {
                let this = this.ml(-indent);
                if !active
                    && skill.is_some()
                    && let Item::Tool { detail, .. } = item
                    && detail.facts.status == ToolStatus::Cancelled
                {
                    return this.child(activity_marker(Symbol("–"), clock, cx));
                }
                if frame.show_activity_icons
                    && let Some(kind) = StepKind::of(item)
                {
                    let working = active.then(|| {
                        (
                            clock,
                            reveal.activity_background(
                                index,
                                chat.preview.selected == Some(index),
                                cx,
                            ),
                        )
                    });
                    let color = if failed {
                        rgb(colors.error)
                    } else if active {
                        rgb(colors.text_secondary)
                    } else {
                        detail_color
                    };
                    return this.child(kind.standard_marker(working, cx).text_color(color));
                }
                if active {
                    return this.child(activity_marker(WorkingIndicator, clock, cx));
                }
                let color = if failed {
                    colors.error
                } else {
                    colors.activity
                };
                this.child(
                    activity_marker(Symbol("•"), clock, cx)
                        .when(!thinking, |marker| marker.text_color(rgb(color))),
                )
            });
        if items.len() > 1
            && !active
            && skill.is_none()
            && matches!(item, Item::Tool { detail, .. } if detail.restored)
            && let Some(label) = window.with_element_namespace(("file-labels", reveal.key), |w| {
                file_label::restored(
                    index,
                    (verb, operand),
                    (detail_color, text_color),
                    separator,
                    width - indent - px(2. * ACTIVITY_PADDING),
                    w,
                    cx,
                )
            })
        {
            row = row.child(target.aria_label(format!("{verb} {operand}")).child(label));
            continue;
        }
        let sweep = Sweep::new(working(item), clock, cx);
        row = row.child(
            target
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .text_color(detail_color)
                        .child(sweep.label(reveal.label(
                            ("verb", index),
                            if skill.is_some() { "read" } else { verb }.to_owned(),
                            window,
                            cx,
                        ))),
                )
                .when_some(skill.as_ref(), |this, (name, path)| {
                    this.child(div().ml(px(4.)).min_w_0().truncate().child(sweep.label(
                        activity::skill_label(name, path.as_deref(), colors, detail_color),
                    )))
                })
                .when(skill.is_none() && !operand.is_empty(), |this| {
                    this.child(
                        div()
                            .ml(px(4.))
                            .min_w_0()
                            .when(thinking, |d| d.flex_1())
                            .truncate()
                            .child(sweep.label(reveal.label(
                                ("operand", index),
                                operand.to_owned(),
                                window,
                                cx,
                            ))),
                    )
                })
                .when(separator, |this| this.child(div().flex_none().child(";"))),
        );
    }
    if active && clock.moving() && (nested || items.len() > 1) {
        // The marker can be outside the viewport when a grouped row wraps.
        row = clock.animate(row);
    }
    if nested && active {
        let mut label = tr("运行中", "Running").to_owned();
        if let Some(d) = duration {
            label.push(' ');
            label.push_str(&e_runtime::format_duration_ms(d.as_millis() as u64));
        }
        row = row.flex_nowrap().child(
            activity::elapsed(label, cx)
                .text_size(compact::time_size(cx))
                .text_color(rgb(colors.text_secondary)),
        );
        if !clock.moving() {
            row = clock.wake_after(row, Duration::from_millis(100));
        }
    } else if let Some(duration) = duration {
        row = row
            .flex_nowrap()
            .when(!nested, |r| r.w_full())
            .child(elapsed(duration, cx).when(nested, |el| el.text_size(compact::time_size(cx))));
        if active && !clock.moving() {
            row = clock.wake_after(row, Duration::from_millis(100));
        }
    }
    row
}

pub(crate) mod callback;

fn fold_target(
    line: Div,
    key: u64,
    token: usize,
    open: bool,
    cx: &mut Context<crate::desktop::Desktop>,
) -> Stateful<Div> {
    line.id(("fold", token))
        .role(Role::Button)
        .aria_expanded(open)
        .cursor_pointer()
        .on_click(cx.listener(move |s, _, _, cx| {
            if let Some(chat) = s.chats.get_mut(&key) {
                chat.toggle_fold(token);
                cx.notify();
            }
        }))
}

pub(crate) struct TranscriptFrame {
    pub pending_layout:
        Rc<std::cell::RefCell<std::collections::HashMap<usize, rich::PendingLayout>>>,
    pub callbacks: callback::Frame,
    pub clock: AnimationClock,
    pub reveal: Reveal,
    pub flight: Option<BubbleFrame>,
    pub read_time: Option<(usize, SharedString, f32)>,
    pub animate: bool,
    pub show_activity_icons: bool,
    pub responding: bool,
}

pub fn transcript(
    frame: &TranscriptFrame,
    chat: &crate::desktop::Chat,
    row_index: Option<usize>,
    deck: &crate::ui::Deck,
    window: &mut Window,
    cx: &mut Context<crate::desktop::Desktop>,
) -> AnyElement {
    let colors = crate::theme::colors(cx);
    zone!("Content.Transcript");
    let reveal = &frame.reveal;
    let flight = frame.flight.as_ref();
    let items = &chat.transcript.items;
    let key = reveal.key;
    let view = cx.weak_entity();
    let preview: Preview = Rc::new(move |token, force, w, cx| {
        let _ = view.update(cx, |s, cx| s.select_tool(key, token, force, w, cx));
    });
    let mut transcript = v_flex()
        .id(("transcript", key))
        .w_full()
        .min_w_0()
        .flex_none()
        .text_size(type_size(15.))
        .text_color(rgb(colors.message))
        .line_height(type_size(27.));
    let rows = &chat.transcript.rows;
    let visible = row_index.map_or(0..rows.len(), |i| i..i + 1);
    for index in visible {
        let row = &rows[index];
        let hidden = |row: &Row| {
            matches!(
                row.kind,
                MessageKind::Activity(
                    Activity::Work | Activity::Detail { .. } | Activity::Progress
                ) | MessageKind::Callback { .. }
            ) || matches!(items.get(row.items.start), Some(Item::CallbackSilent))
        };
        if deck.bot.is_some() && hidden(row) {
            continue;
        }
        let previous = if deck.bot.is_some() {
            rows[..index].iter().rev().find(|r| !hidden(r))
        } else {
            rows[..index].last()
        };
        let gap = row.kind.gap_after(previous);
        let mut stack = v_flex().min_w_0().w_full().flex_none().mt(px(gap));
        let range = &row.items;
        let i = range.start;
        let token = chat.transcript.index.token(i);
        let local =
            chat.motion.fold_motion.as_ref().and_then(|(changed, at)| {
                (changed.start == i || changed.contains(&i)).then_some(*at)
            });
        let opacity = 0.60 + 0.40 * entrance(local, 150., window, cx);
        if let Some(Fold::Middle(count)) = row.fold {
            let open = range.is_empty();
            let (marker, label) = if open {
                ("⌃", tr("收起", "Collapse").to_owned())
            } else {
                (
                    "…",
                    format!("{} {count} {}", tr("展开", "Show"), tr("行", "more")),
                )
            };
            stack = stack.child(
                fold_target(div(), key, token, open, cx)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .pl(px(ACTIVITY_PADDING))
                    .child(activity_marker(Symbol(marker), &frame.clock, cx))
                    .opacity(opacity)
                    .text_size(type_size(13.))
                    .line_height(type_size(ACTIVITY_HEIGHT))
                    .text_color(rgb(colors.activity_detail))
                    .hover(|s| s.text_color(rgb(colors.message)))
                    .child(label),
            );
            transcript = transcript.child(stack);
            continue;
        }
        let item = &items[i];
        match item {
            Item::BotDispatch(link) => {
                let Some(bot) = deck
                    .bot
                    .as_ref()
                    .filter(|_| chat.remote.is_none() && link.owner == chat.session.info.id)
                else {
                    continue;
                };
                stack = stack.child(bot.card(key, token, link, window, cx));
            }
            Item::Btw(BtwExchange {
                question: message, ..
            })
            | Item::User(message)
            | Item::Skill { message, .. } => {
                let files = if chat.remote.is_none() && matches!(item, Item::User(_)) {
                    crate::attachments::split(message).and_then(|(body, mapping)| {
                        chat.transcript
                            .sent_files
                            .get(mapping)
                            .map(|cards| (body, cards))
                    })
                } else {
                    None
                };
                let message = files.map_or(message.as_str(), |(body, _)| body);
                let body = window.with_element_namespace(("message-body", key), |window| {
                    shared_body(token, message, window)
                });
                let mut bubble = v_flex()
                    .id(("bubble", token))
                    .max_w(relative(crate::ui::Deck::BUBBLE_FRACTION))
                    .min_w_0()
                    .when_some(flight.filter(|frame| frame.index == i), |el, frame| {
                        el.relative()
                            .top(px(32. * (1. - frame.progress)))
                            .opacity(frame.progress)
                    });
                if let Some((_, cards)) = files.filter(|(_, cards)| !cards.is_empty()) {
                    bubble =
                        bubble.child(window.with_element_namespace(
                            format!("sent-files:{key}:{token}"),
                            |window| deck.sent_cards(cards, window, cx),
                        ));
                }
                let sent = matches!(item, Item::User(_))
                    .then(|| {
                        crate::ui::citations::sent(key, token, message, &chat.session.info.id, cx)
                    })
                    .flatten();
                let copy_body: SharedString = if sent.is_some() {
                    e_runtime::reply_citations::visible_text(&body)
                        .into_owned()
                        .into()
                } else {
                    body.clone()
                };
                let surface = div()
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |s, _, w, cx| {
                            cx.stop_propagation();
                            if !copy_body.is_empty() {
                                s.message_context(
                                    key,
                                    tr("复制消息", "Copy message"),
                                    copy_body.clone(),
                                    w,
                                    cx,
                                );
                            }
                        }),
                    )
                    .min_w_0()
                    .px(px(18.))
                    .py(px(13.))
                    .map(|surface| {
                        if matches!(item, Item::Btw(_)) {
                            surface.aside_bubble(false, cx)
                        } else {
                            surface.bubble(cx)
                        }
                    })
                    .when_some(
                        match item {
                            Item::Skill { name, .. } => Some(name),
                            _ => None,
                        },
                        |el, name| {
                            el.child(target(token, &preview).text_size(type_size(13.)).child(
                                skill_identity(name, None, colors, rgb(colors.activity_detail)),
                            ))
                        },
                    )
                    .when(!message.is_empty(), |el| {
                        el.child(
                            div().cursor_text().child(match sent {
                                Some(view) => view.into_any_element(),
                                None => base::SelectableText::new("message", body)
                                    .document_order(i as u64)
                                    .into_any_element(),
                            }),
                        )
                    });
                let receipt = |label: SharedString, opacity: f32| {
                    div()
                        .absolute()
                        .top(relative(1.))
                        .mt(px(4.))
                        .right_0()
                        .text_size(type_size(11.))
                        .line_height(type_size(15.))
                        .text_color(rgb(colors.text_secondary))
                        .opacity(0.72 * opacity)
                        .child(label)
                };
                let bubble = bubble.child(surface);
                if deck.bot.is_some()
                    && let Some(id) = chat.transcript.steering(i)
                {
                    stack = stack.child(
                        crate::ui::steering_bubble(key, chat, id, bubble, window, cx)
                            .relative()
                            .child(receipt("未读".into(), 1.)),
                    );
                } else {
                    let mut line = h_flex().justify_end().child(bubble);
                    if let Some((target, label, opacity)) = &frame.read_time
                        && *target == token
                        && matches!(item, Item::User(_))
                    {
                        line = line.relative().child(receipt(label.clone(), *opacity));
                    }
                    stack = stack.child(line);
                }
                if let Item::Btw(exchange) = item {
                    let mut reply = v_flex()
                        .min_w_0()
                        .max_w(relative(crate::ui::Deck::BUBBLE_FRACTION))
                        .px(px(18.))
                        .py(px(13.))
                        .aside_bubble(true, cx);
                    reply = match &exchange.state {
                        BtwState::Pending => reply.child(
                            progress(tr("思考中…", "Thinking…"), &frame.clock, cx)
                                .text_color(rgb(colors.message_user_text)),
                        ),
                        BtwState::Interrupted => reply.child(tr("已中断", "Interrupted")),
                        BtwState::Failed(reason) => reply.child(format!(
                            "{}: {reason}",
                            tr("旁问失败", "Side question failed")
                        )),
                        BtwState::Answered(markdown) => {
                            let body = shared_body(("aside-answer", token), markdown, window);
                            let prose = rich::prose(body.clone(), ("aside-tex", token), window, cx);
                            let (prose, icons) = links::icons::decorate(
                                prose,
                                chat.markdown().cwd(),
                                false,
                                ("aside-links", token),
                                window,
                                cx,
                            );
                            reply
                                .child(chat.markdown().view(
                                    base::TextView::markdown(("aside-markdown", token), prose),
                                    icons,
                                    None,
                                    cx,
                                ))
                                .child(h_flex().mt(px(4.)).child(controls::copy(
                                    || tr("复制回复", "Copy reply"),
                                    key,
                                    token,
                                    body,
                                    window,
                                    cx,
                                )))
                        }
                    };
                    stack = stack.child(h_flex().mt(px(10.)).child(reply));
                }
            }
            Item::ChildResult {
                task,
                watch,
                command,
                command_log,
                label,
                succeeded,
                summary,
                ..
            } => {
                let flight = frame.callbacks.flight(task.as_deref());
                let summary = if !summary.trim().is_empty() {
                    summary.as_str()
                } else if *succeeded {
                    tr("已完成", "Completed")
                } else {
                    tr("未完成", "Unsuccessful")
                };
                stack = stack.child(
                    h_flex()
                        .w_full()
                        .pl(px(ACTIVITY_PADDING))
                        .gap(px(8.))
                        .text_size(mono(cx, 13.))
                        .when(row.grouped_callback(rows.get(index + 1)), |line| {
                            line.line_height(mono(cx, ACTIVITY_HEIGHT))
                        })
                        .child(
                            callback::result_head(
                                label.clone(),
                                callback::Marker::for_task(*command, *watch),
                                if *succeeded {
                                    colors.success
                                } else {
                                    colors.error
                                },
                                flight,
                                cx,
                            )
                            .max_w(relative(0.5)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font(mono_font(cx))
                                .text_color(rgb(colors.activity_detail))
                                .opacity(flight.map_or(1., callback::Flight::summary))
                                .child(summary.to_owned()),
                        )
                        .when_some(
                            command_log
                                .clone()
                                .filter(|_| chat.remote.is_none() && flight.is_none()),
                            |row, path| {
                                row.child(
                                    div()
                                        .id(("command-log", token))
                                        .cursor_pointer()
                                        .text_color(rgb(colors.activity_detail))
                                        .child(tr("查看日志", "Open log"))
                                        .on_click(move |_, _, cx| cx.reveal_path(&path)),
                                )
                            },
                        ),
                );
            }
            Item::Progress(label) => stack = stack.child(progress(label.clone(), &frame.clock, cx)),
            Item::Status(s) => stack = stack.child(status::row(s, &frame.clock, cx)),
            Item::Failure { text, code } => {
                let body = window.with_element_namespace(("failure-body", key), |window| {
                    shared_body(token, text, window)
                });
                stack = stack.child(failure::FailureRow {
                    body,
                    kind: failure::classify(text, code.as_deref()),
                    expanded: chat.transcript.expanded_failures.contains(&token),
                    width: px(deck.width.max(1.)),
                    key,
                    index: i,
                    token,
                    source: chat.transcript.index.source(i),
                    view: cx.weak_entity(),
                });
            }
            Item::Notice(_) | Item::CallbackSilent | Item::TurnOutcome(_) => {
                stack = stack.child(
                    div()
                        .text_center()
                        .text_size(type_size(13.))
                        .text_color(rgb(colors.message_secondary))
                        .child(text(&items[i]).to_owned()),
                );
            }
            Item::Answer(answer) => {
                let (body, prose, icons, media) =
                    window.with_element_namespace(("reply-body", key), |window| {
                        window.with_element_namespace(token, |window| {
                            let body = shared_body("source", &answer.text, window);
                            let documents = links::documents::Documents::prepare(
                                chat,
                                i,
                                &body,
                                deck.style.thumbnails,
                                window,
                                cx,
                            );
                            let display = documents
                                .as_ref()
                                .and_then(|d| d.display(cx))
                                .unwrap_or_else(|| body.clone());
                            let prose = rich::prose(display, "tex", window, cx);
                            let (prose, images) =
                                if !answer.unfinished && links::images::candidate(&prose) {
                                    crate::ui::ReplyImages::prepare(chat, i, prose, window, cx)
                                } else {
                                    (prose, None)
                                };
                            let (prose, icons) = links::icons::decorate(
                                prose,
                                chat.markdown().cwd(),
                                false,
                                "links",
                                window,
                                cx,
                            );
                            (body, prose, icons, rich::ReplyMedia { images, documents })
                        })
                    });
                let state = reveal.reply(token, prose.clone(), window, cx);
                // The reply and its nested tables can finish parsing on different frames.
                let layout = row_index.and_then(|row| {
                    let pending =
                        !prose.is_empty() && state.read(cx).rendered_text().source().is_empty();
                    let tables = prose.contains('|');
                    if !pending && !tables {
                        return None;
                    }
                    let layout = rich::PendingLayout::default();
                    if pending {
                        layout.mark();
                    }
                    frame
                        .pending_layout
                        .borrow_mut()
                        .insert(row, layout.clone());
                    tables.then_some(layout)
                });
                let replies = chat.transcript.citation_replies.clone();
                let measured = state.clone();
                let non_virtual = chat.viewport.list.is_none();
                let scroll = non_virtual.then(|| chat.viewport.scroll.clone());
                let blocks = (!answer.unfinished
                    && (prose.contains(['|', '\t'])
                        || prose.contains("```")
                        || prose.contains("~~~")
                        || prose.contains("    ")))
                .then(|| {
                    let blocks = window.use_keyed_state(("reply-blocks", token), cx, |_, _| {
                        ReplyBlocks::default()
                    });
                    blocks.update(cx, |blocks, _| {
                        blocks.views.clear();
                        blocks.scroll = scroll.clone();
                    });
                    blocks
                });
                let painted_blocks = blocks.clone();
                let reply = base::TextView::new(&state).on_reveal(move |line, w, _| {
                    reveal_line(scroll.as_ref(), line, w);
                });
                let reply = chat
                    .markdown()
                    .reply(reply, icons, media.clone(), layout, blocks, cx);
                let copy_body = body.clone();
                stack = stack.child(
                    div()
                        .on_mouse_up(
                            MouseButton::Right,
                            cx.listener(move |s, _, w, cx| {
                                cx.stop_propagation();
                                if links::context_available(cx) {
                                    s.message_context(
                                        key,
                                        tr("复制回复", "Copy reply"),
                                        copy_body.clone(),
                                        w,
                                        cx,
                                    );
                                }
                            }),
                        )
                        .w_full()
                        .min_w_0()
                        .on_prepaint(move |bounds, w, cx| {
                            let clip = w.content_mask().bounds;
                            let visible = bounds.intersects(&clip);
                            if non_virtual || visible {
                                replies.painted(token, &measured, painted_blocks, clip, cx);
                            }
                            if visible {
                                if let Some(documents) = media.documents {
                                    documents.load(key, w, cx);
                                }
                                if let Some(images) = media.images {
                                    images.load(key, w, cx);
                                }
                            }
                        })
                        .child(reply),
                );
                stack = stack.child(
                    h_flex()
                        .gap(px(4.))
                        .mt(px(4.))
                        .child(controls::copy(
                            || crate::i18n::tr("复制回复", "Copy reply"),
                            key,
                            token,
                            body,
                            window,
                            cx,
                        ))
                        .when_some(answer.completed.clone(), |row, time| {
                            row.child(
                                div()
                                    .font(mono_font(cx))
                                    .text_size(mono(cx, 12.))
                                    .text_color(rgb(colors.activity_detail))
                                    .child(time),
                            )
                        }),
                );
            }
            Item::Thinking(_) | Item::Tool { .. } => {
                let step = matches!(row.fold, Some(Fold::Step { .. }));
                if let Some(Fold::Step { kind, end, .. }) = row.fold {
                    stack = stack.child(compact::header(
                        frame,
                        chat,
                        i..end,
                        kind,
                        range.is_empty(),
                        window,
                        cx,
                    ));
                } else {
                    stack = stack.child(
                        activity_row(frame, row, px(deck.width), chat, &preview, window, cx)
                            .opacity(opacity),
                    );
                }
                let gallery = row
                    .gallery_range()
                    .and_then(|r| crate::ui::activity_gallery(chat, key, r, window, cx));
                if step || row.detail() {
                    let connected =
                        |r: &Row| r.detail() || matches!(r.fold, Some(Fold::Step { .. }));
                    stack = compact::connect(
                        stack,
                        row.detail(),
                        rows[..index].last().is_some_and(connected),
                        gallery.is_some() || rows.get(index + 1).is_some_and(connected),
                        cx,
                    );
                }
                if let Some(gallery) = gallery {
                    stack = stack.child(div().pl(activity_text_inset(cx)).child(gallery));
                }
            }
        }
        transcript = transcript.child(stack);
    }
    transcript.into_any_element()
}

pub fn restored_read(item: &Item, cwd: &std::path::Path) -> Option<String> {
    let Item::Tool { label, detail, .. } = item else {
        return None;
    };
    if !detail.restored {
        return None;
    }
    let path = if let Section::Source { path, .. } = &detail.result {
        path.as_str()
    } else {
        let (verb, operand) = label
            .trim()
            .split_once(char::is_whitespace)
            .unwrap_or((label, ""));
        let read = detail.facts.operation.map_or_else(
            || {
                matches!(
                    verb.to_ascii_lowercase().as_str(),
                    "read" | "读取" | "read_file" | "readfile" | "view" | "view_file"
                )
            },
            |op| op == e_runtime::tool_observation::Operation::Read,
        );
        if !read {
            return None;
        }
        let operand = operand.trim_start();
        if operand == PROTECTED_DETAIL {
            return None;
        }
        if operand.is_empty() {
            detail.facts.operand.as_deref().unwrap_or_default()
        } else {
            operand
        }
    };
    if path.is_empty() {
        return Some(tr("路径不可用", "Path unavailable").to_owned());
    }
    Some(cwd.join(path).display().to_string())
}

#[derive(Clone)]
pub(crate) struct PreviewFrame {
    pub index: Option<usize>,
    source: Option<Source>,
    pub path: Option<String>,
    pub scroll: ScrollHandle,
    listing: Option<Rc<code::Listing>>,
    pub remote_copy: Option<RemoteCopy>,
}

#[derive(Clone)]
pub(crate) struct RemoteCopy {
    media: crate::port::Media,
    text: SharedString,
}

impl RemoteCopy {
    fn current(&self, chat: &crate::desktop::Chat) -> bool {
        !self.media.0.is_closed()
            && chat
                .media
                .as_ref()
                .is_some_and(|media| media.0.same_channel(&self.media.0))
    }
}

impl PreviewFrame {
    pub(crate) fn masked_body(&self, cx: &App) -> Div {
        code::masked(self.listing.as_deref(), cx)
    }
}

pub(crate) fn protected(item: &Item) -> bool {
    matches!(item, Item::Tool { label, .. } if label.contains(PROTECTED_DETAIL))
}

pub(crate) fn preview_frame(
    key: u64,
    chat: &crate::desktop::Chat,
    window: &mut Window,
    cx: &mut App,
) -> PreviewFrame {
    let index = chat.selected_index();
    let source = index.map(|i| chat.transcript.index.source(i));
    let item = index.and_then(|i| chat.transcript.items.get(i));
    let path = item
        .filter(|_| chat.remote.is_none() && !chat.preview.manual_preview)
        .and_then(|i| restored_read(i, &chat.session.info.cwd));
    let mut next = PreviewFrame {
        index,
        source,
        path,
        scroll: chat.preview.detail.clone(),
        listing: None,
        remote_copy: None,
    };
    let mut pending = false;
    if next.path.is_none()
        && let Some(Item::Tool {
            label,
            detail,
            snapshot,
            ..
        }) = item
    {
        let owner = source.expect("selected tool owner");
        let media = chat.media.as_ref().filter(|_| chat.remote.is_some());
        let snapshot = if chat.remote.is_some() {
            &None
        } else {
            snapshot
        };
        let state = window.use_keyed_state(("tool-snapshot", key), cx, |window, cx| {
            SnapshotBody::start(owner, label, detail, snapshot, media, window, cx)
        });
        let current = state.read(cx);
        let same_subscription = match (&current.media, media) {
            (None, None) => true,
            (Some(old), Some(new)) => old.0.same_channel(&new.0),
            _ => false,
        };
        if current.request.owner != owner || !same_subscription {
            state.update(cx, |state, cx| {
                *state = SnapshotBody::start(owner, label, detail, snapshot, media, window, cx);
            });
        }
        if !media.is_some_and(|m| m.0.is_closed()) {
            let loaded = state.read(cx);
            next.listing = loaded.body.clone();
            next.remote_copy = loaded.remote_copy.clone();
        }
        pending = next.listing.is_none();
    }
    window.with_global_id(("displayed-preview", key).into(), |id, window| {
        window.with_element_state(id, |previous: Option<PreviewFrame>, _| {
            if pending
                && let Some(mut old) = previous
                && (chat.remote.is_none()
                    || old
                        .remote_copy
                        .as_ref()
                        .is_some_and(|copy| copy.current(chat)))
                && let Some(index) = old
                    .source
                    .and_then(|source| chat.transcript.index.current(source))
            {
                old.index = Some(index);
                return (old.clone(), old);
            }
            (next.clone(), next)
        })
    })
}

pub(crate) fn detail(
    key: u64,
    item: &Item,
    chat: &crate::desktop::Chat,
    frame: &PreviewFrame,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let colors = crate::theme::colors(cx);
    if let Some(listing) = &frame.listing {
        return code::tool(listing, cx);
    }
    if matches!(item, Item::Tool { .. }) {
        return div().into_any_element();
    }
    let body = match item {
        Item::Skill { name, message, .. } => format!("[skill] {name}\n{message}").into(),
        _ => shared_body(("preview-body", key), text(item), window),
    };
    let container = div()
        .id(("preview-text", key))
        .cursor_text()
        .w_full()
        .min_w_0()
        .flex_none()
        .p(px(22.))
        .text_size(type_size(15.))
        .text_color(rgb(colors.message))
        .line_height(type_size(27.));
    if matches!(item, Item::Thinking(_)) {
        let prose = rich::prose(body, ("preview-tex", key), window, cx);
        let (prose, icons) = links::icons::decorate(
            prose,
            chat.markdown().cwd(),
            false,
            ("preview-links", key),
            window,
            cx,
        );
        container.child(chat.markdown().view(
            base::TextView::markdown(("detail-markdown", key), prose),
            icons,
            None,
            cx,
        ))
    } else {
        container.child(base::SelectableText::new("body", body))
    }
    .into_any_element()
}

#[cfg(test)]
mod snapshot_tests;

fn load_snapshot(snapshot: &Snapshot) -> std::io::Result<ToolDetail> {
    let facts = snapshot
        .value
        .load(&snapshot.root, &snapshot.value.conversation)?;
    Ok(crate::live::snapshot_detail(facts))
}

fn preview_sections(
    detail: &ToolDetail,
) -> impl Iterator<Item = (std::ops::Range<usize>, code::Section<'_>)> {
    detail.sections.iter().map(|(range, section)| {
        let style = match section {
            Section::Plain => code::Section::Plain,
            Section::Name => code::Section::Name,
            Section::Path => code::Section::Path,
            Section::Json => code::Section::Json,
            Section::Command => code::Section::Command,
            Section::Terminal => code::Section::Terminal,
            Section::Source { path, start } => code::Section::Source {
                path,
                start: *start,
            },
            Section::Diff { path, start } => code::Section::Diff {
                path,
                start: *start,
            },
        };
        (range.clone(), style)
    })
}

fn listing(label: &str, detail: &ToolDetail) -> code::Listing {
    code::Listing::new(label, &detail.raw, preview_sections(detail))
}

struct PreviewRequest {
    owner: Source,
    snapshot: Option<Arc<Snapshot>>,
    label: String,
    fallback: ToolDetail,
}

impl PreviewRequest {
    fn prefix(detail: &ToolDetail) -> &str {
        // Include one extra character so the listing can report clipping.
        &detail.raw[..detail.raw.ceil_char_boundary(code::MAX_BYTES + 1)]
    }

    fn load(&self) -> code::Listing {
        let Some(snapshot) = &self.snapshot else {
            return listing(&self.label, &self.fallback);
        };
        let detail = load_snapshot(snapshot).unwrap_or_else(|error| {
            let mut fallback = self.fallback.clone();
            fallback.push(
                Section::Plain,
                &format!(
                    "[{}{error}]",
                    tr("无法读取本地快照：", "Could not read local snapshot: ")
                ),
            );
            fallback
        });
        listing(&self.label, &detail)
    }
}

// Only the visible Preview owns a job and its bounded, styled rows.
struct SnapshotBody {
    media: Option<crate::port::Media>,
    request: Arc<PreviewRequest>,
    body: Option<Rc<code::Listing>>,
    remote_copy: Option<RemoteCopy>,
    _task: Task<()>,
}

impl SnapshotBody {
    fn start(
        owner: Source,
        label: &str,
        detail: &ToolDetail,
        snapshot: &Option<Arc<Snapshot>>,
        media: Option<&crate::port::Media>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let handle = window.window_handle();
        let request = Arc::new(PreviewRequest {
            owner,
            snapshot: snapshot.clone(),
            label: label.to_owned(),
            fallback: ToolDetail {
                raw: PreviewRequest::prefix(detail).to_owned(),
                sections: detail.sections.clone(),
                facts: detail.facts.clone(),
                ..Default::default()
            },
        });
        let job = request.clone();
        let remote = media.is_some() || detail.remote.is_some();
        let resource = media.cloned().zip(detail.remote.clone());
        let task = cx.spawn(async move |this, cx| {
            let wanted = job.clone();
            let (body, copy) = cx
                .background_executor()
                .spawn(async move {
                    if !remote {
                        return (job.load(), None);
                    }
                    let unavailable = tr("主机未提供预览", "Preview unavailable on host");
                    let loaded = async {
                        let (media, occurrence) = resource.ok_or(unavailable)?;
                        let bytes = media
                            .read(
                                occurrence,
                                e_runtime::remote_resources::ResourceKind::Preview,
                            )
                            .await
                            .ok_or(unavailable)?;
                        crate::live::remote_preview(&bytes).map(|detail| (media, detail))
                    }
                    .await;
                    match loaded {
                        Ok((media, mut detail)) => {
                            detail.facts.clone_from(&job.fallback.facts);
                            (listing(&job.label, &detail), Some((media, detail.raw)))
                        }
                        Err(message) => (
                            listing(&job.label, &ToolDetail::from(message.to_owned())),
                            None,
                        ),
                    }
                })
                .await;
            let current = this.update(cx, |state, _| {
                let current = Arc::ptr_eq(&state.request, &wanted);
                if current {
                    state.body = Some(Rc::new(body));
                    state.remote_copy = copy.map(|(media, raw)| RemoteCopy {
                        media,
                        text: raw.into(),
                    });
                }
                current
            });
            if current.unwrap_or(false) {
                let _ = cx.update_window(handle, |_, window, _| window.refresh());
            }
        });
        Self {
            media: media.cloned(),
            request,
            body: None,
            remote_copy: None,
            _task: task,
        }
    }
}

/// Full original text for copying; snapshot-backed tools load off the UI thread.
pub fn copy(
    chat: &crate::desktop::Chat,
    source: Source,
    remote: Option<&RemoteCopy>,
    cx: &mut App,
) {
    let Some(index) = chat.transcript.index.current(source) else {
        return;
    };
    let item = &chat.transcript.items[index];
    if chat.remote.is_some() && matches!(item, Item::Tool { .. }) {
        if let Some(copy) = remote.filter(|copy| copy.current(chat)) {
            cx.write_to_clipboard(ClipboardItem::new_string(copy.text.to_string()));
        }
        return;
    }
    let Item::Tool {
        snapshot: Some(snapshot),
        detail,
        ..
    } = item
    else {
        cx.write_to_clipboard(ClipboardItem::new_string(text(item).to_owned()));
        return;
    };
    let snapshot = snapshot.clone();
    let fallback = detail.clone();
    cx.spawn(async move |cx| {
        let body = cx
            .background_executor()
            .spawn(async move { load_snapshot(&snapshot) })
            .await
            .unwrap_or(fallback);
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(body.raw)));
    })
    .detach();
}
