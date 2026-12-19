mod chart;
mod code;
use e_desktop::Glyph;
use e_desktop::components::copy as controls;
use e_runtime::{
    shared_session::{BtwExchange, BtwState},
    tool_observation::PROTECTED_DETAIL,
};
mod fence;
mod file_label;
mod graphics;
mod indicator;
pub(crate) use indicator::AnimationClock;
use indicator::{MessageIndicator, Symbol, WorkingIndicator};
use rows::{Activity, MessageKind};
pub(crate) mod links;
mod mermaid;
mod reveal;
mod rich;
mod rows;
pub use rows::{Fold, Row, rows};
mod send;
mod status;
pub(crate) use reveal::Reveal;
pub(crate) use rich::MarkdownWorkspace;
pub(crate) use send::BubbleFrame;
pub(crate) use send::SendFlight;

use std::{rc::Rc, sync::Arc};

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
use e_desktop::components::{motion::entrance, surface::Surface};

type Preview = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;
use crate::typography::{mono, mono_font, text as type_size};

pub fn auto_preview(item: &Item) -> bool {
    match item {
        Item::Tool { .. } => true,
        Item::Thinking(body) => !body.trim().is_empty(),
        _ => false,
    }
}

pub fn previewable(item: &Item) -> bool {
    matches!(item, Item::Skill { .. }) || auto_preview(item)
}

pub fn title(item: &Item, cx: &App) -> AnyElement {
    match item {
        Item::Btw(_) | Item::User(_) => tr("用户消息", "User message"),
        Item::Skill { .. } => tr("技能调用", "Skill invocation"),
        Item::Answer(_) => tr("助手回复", "Assistant reply"),
        Item::Thinking(_) => tr("思考过程", "Thinking"),
        Item::Notice(_) | Item::Progress(_) | Item::Status(_) | Item::TurnOutcome(_) => {
            tr("提示", "Notice")
        }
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
        | Item::Thinking(s)
        | Item::Notice(s)
        | Item::Progress(s)
        | Item::TurnOutcome(s) => s,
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

fn markdown(
    view: base::TextView,
    cwd: Arc<std::path::Path>,
    extensions: base::MarkdownExtensions,
    cx: &App,
) -> base::TextView {
    view.style(crate::theme::markdown_style(cx).clone())
        .markdown_extensions(extensions)
        .link_tooltip(links::tooltip)
        .shared_code_block_highlighter(code::fences(crate::theme::is_light(cx)))
        .scrollable(false)
        .selectable(true)
        // A transcript must never load an agent-supplied file or URL on paint.
        .image_source(|_| {
            ImageSource::Custom(Arc::new(|_, _| {
                Some(Err(ImageCacheError::Asset(
                    tr("未加载图片", "Image not loaded").into(),
                )))
            }))
        })
        .on_link_click(move |url, event, w, cx| links::click(url, event, &cwd, w, cx))
        .w_full()
        .text_size(type_size(15.))
        .line_height(type_size(27.))
}

fn target(index: usize, preview: &Preview) -> Stateful<Div> {
    let preview = preview.clone();
    div()
        .id(("inspect", index))
        .cursor_pointer()
        .on_click(move |ev, window, cx| preview(index, ev.click_count() >= 2, window, cx))
}

fn tool_parts(label: &str) -> (&str, &str) {
    let label = label[..label.floor_char_boundary(512)]
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    label
        .split_once(char::is_whitespace)
        .map_or((label, ""), |(verb, arg)| (verb, arg.trim_start()))
}

fn foldable_file(label: &str) -> bool {
    matches!(
        tool_parts(label).0.to_ascii_lowercase().as_str(),
        "读取"
            | "编辑"
            | "read"
            | "view"
            | "edit"
            | "replace"
            | "insert"
            | "read_file"
            | "read_image"
            | "view_image"
            | "edit_file"
            | "apply_patch"
    )
}

fn file_tool(label: &str) -> bool {
    foldable_file(label)
        || matches!(
            tool_parts(label).0,
            "写入" | "write" | "Write" | "write_file" | "create" | "Create"
        )
}

pub(crate) const ACTIVITY_PADDING: f32 = 5.;
pub(crate) const ACTIVITY_HEIGHT: f32 = 20.;
const MARKER_WIDTH: f32 = 14.;
const MARKER_GAP: f32 = 4.;

fn marker_inset(cx: &App) -> Pixels {
    let ty = crate::typography::current(cx);
    mono(cx, MARKER_WIDTH).to_pixels(ty.rem(ty.conversation)) + px(MARKER_GAP)
}

pub(crate) fn activity_text_inset(cx: &App) -> Pixels {
    marker_inset(cx) + px(ACTIVITY_PADDING)
}

pub(crate) fn activity_icon(icon: Div, cx: &App) -> Div {
    icon.w(mono(cx, MARKER_WIDTH)).mr(px(MARKER_GAP))
}

fn activity_marker(indicator: impl MessageIndicator, clock: &AnimationClock, cx: &App) -> Div {
    activity_icon(div().flex_none().child(indicator.render(clock, cx)), cx)
}

fn progress(label: impl IntoElement, clock: &AnimationClock, cx: &App) -> Div {
    h_flex()
        .pl(px(ACTIVITY_PADDING))
        .font(mono_font(cx))
        .text_size(mono(cx, 13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT))
        .text_color(rgb(crate::theme::colors(cx).activity_detail))
        .child(activity_marker(WorkingIndicator, clock, cx))
        .child(label)
}

pub(crate) fn responding(rows: &[Row], clock: &AnimationClock, cx: &App) -> (Pixels, Div) {
    let gap = MessageKind::Activity(Activity::Responding).gap_after(rows.last());
    (
        px(gap),
        progress(tr("响应中...", "Responding..."), clock, cx),
    )
}

fn skill_identity(
    name: &str,
    path: Option<&str>,
    colors: crate::theme::Colors,
    at: Rgba,
) -> StyledText {
    const TAG: &str = "[skill] ";
    let foreground = |color: Rgba| HighlightStyle {
        color: Some(color.into()),
        ..Default::default()
    };
    let mut text = format!("{TAG}{name}");
    let mut spans = vec![
        (0..TAG.len(), foreground(rgb(colors.rose))),
        (TAG.len()..text.len(), foreground(rgb(colors.mist))),
    ];
    if let Some(path) = path {
        let start = text.len();
        text.push_str(" at ");
        spans.push((start..text.len(), foreground(at)));
        text.push_str(path);
    }
    StyledText::new(text).with_highlights(spans)
}

fn activity_row(
    frame: &TranscriptFrame,
    range: &std::ops::Range<usize>,
    width: Pixels,
    chat: &crate::desktop::Chat,
    preview: &Preview,
    window: &mut Window,
    cx: &mut App,
) -> Div {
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
    let mut row = h_flex()
        .min_w_0()
        .pl(indent)
        .flex_wrap()
        .font(mono_font(cx))
        .text_size(mono(cx, 13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT));
    let active = items
        .iter()
        .any(|item| matches!(item, Item::Tool { timing, .. } if timing.active()));
    let duration = match items {
        [
            Item::Tool {
                label,
                timing,
                detail,
                ..
            },
        ] if detail.skill_read.is_none() && !foldable_file(label) => timing.elapsed(),
        _ => None,
    };
    for (offset, item) in items.iter().enumerate() {
        let index = chat.transcript.index.token(first + offset);
        let skill = match item {
            Item::Tool { detail, .. } => detail.skill_read.as_deref().map(|name| {
                let cwd = &chat.session.info.cwd;
                let name = if name.is_empty() {
                    cwd.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("SKILL.md")
                } else {
                    name
                };
                let path = match &detail.result {
                    Section::Source { path, .. } => Some(
                        e_runtime::agent::tool::workspace_relative_path(path, cwd.to_str()),
                    ),
                    _ => None,
                };
                (name, path, detail.facts.status)
            }),
            _ => None,
        };
        let excerpt;
        let protected;
        let (verb, arg) = match item {
            Item::Thinking(body) => {
                excerpt = window.with_element_namespace(("thinking", reveal.key), |window| {
                    rich::thinking_excerpt(body, index, window)
                });
                (tr("思考", "Thinking"), excerpt.as_ref())
            }
            Item::Tool { label, .. } => {
                let (verb, arg) = tool_parts(label);
                if let Some(status) = arg.strip_prefix(PROTECTED_DETAIL) {
                    protected = format!("{}{status}", tr("(敏感信息保护)", PROTECTED_DETAIL));
                    (verb, protected.as_str())
                } else {
                    (verb, arg)
                }
            }
            _ => continue,
        };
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
        let emphasis = if selected == Some(index) {
            1.
        } else {
            reveal.ink(index)
        };
        let ink = |base, bright| rgb(base).blend(rgb(bright).opacity(emphasis));
        let detail_color = ink(colors.activity_detail, colors.message_secondary);
        let text_color = ink(colors.activity, colors.message);
        let separator = offset + 1 < items.len();
        let target = reveal
            .activity
            .item(index, target(index, preview))
            .when(thinking, |item| item.w_full())
            .when(duration.is_some(), |item| item.flex_1())
            .flex()
            .items_center()
            .min_w_0()
            .max_w_full()
            .min_h(mono(cx, ACTIVITY_HEIGHT))
            .rounded(px(radius.sm.into()))
            .px(px(ACTIVITY_PADDING))
            .text_color(text_color)
            .tooltip(e_desktop::components::tooltip(tooltip))
            .when(offset == 0, |this| {
                let this = this.ml(-indent);
                if active {
                    return this.child(activity_marker(WorkingIndicator, clock, cx));
                }
                use e_runtime::shared_session::ToolStatus;
                let marker = match skill.as_ref().map(|s| s.2) {
                    Some(ToolStatus::Failed) => {
                        activity_marker(Symbol("×"), clock, cx).text_color(rgb(colors.error))
                    }
                    Some(ToolStatus::Cancelled) => activity_marker(Symbol("–"), clock, cx),
                    _ => activity_marker(Symbol("•"), clock, cx),
                };
                this.child(marker)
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
        row = row.child(
            target
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .text_color(detail_color)
                        .child(reveal.label(
                            ("verb", index),
                            if skill.is_some() { "read" } else { verb }.to_owned(),
                            window,
                            cx,
                        )),
                )
                .when_some(skill.as_ref(), |this, (name, path, _)| {
                    this.child(div().ml(px(4.)).min_w_0().truncate().child(skill_identity(
                        name,
                        path.as_deref(),
                        colors,
                        detail_color,
                    )))
                })
                .when(skill.is_none() && !operand.is_empty(), |this| {
                    this.child(
                        div()
                            .ml(px(4.))
                            .min_w_0()
                            .when(thinking, |d| d.flex_1())
                            .truncate()
                            .child(reveal.label(
                                ("operand", index),
                                operand.to_owned(),
                                window,
                                cx,
                            )),
                    )
                })
                .when(separator, |this| this.child(div().flex_none().child(";"))),
        );
    }
    if let Some(duration) = duration {
        row = row.flex_nowrap().w_full().child(
            div()
                .flex_none()
                .ml(px(8.))
                .text_color(rgb(colors.activity_detail))
                .child(e_runtime::format_duration_ms(duration.as_millis() as u64)),
        );
    }
    row
}

pub(crate) struct TranscriptFrame {
    pub clock: AnimationClock,
    pub reveal: Reveal,
    pub flight: Option<BubbleFrame>,
    pub animate: bool,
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
        let gap = row.kind.gap_after(rows[..index].last());
        let mut stack = v_flex().min_w_0().w_full().flex_none().mt(px(gap));
        let range = &row.items;
        let i = range.start;
        let token = chat.transcript.index.token(i);
        let local =
            chat.motion.fold_motion.as_ref().and_then(|(changed, at)| {
                (changed.start == i || changed.contains(&i)).then_some(*at)
            });
        let opacity = 0.60 + 0.40 * entrance(local, 150., window, cx);
        if let Some(fold) = row.fold {
            let (marker, label) = match fold {
                Fold::Middle(_) if range.is_empty() => ("⌃", tr("收起", "Collapse").to_owned()),
                Fold::Middle(count) => (
                    "…",
                    format!("{} {count} {}", tr("展开", "Show"), tr("行", "more")),
                ),
                Fold::Entries { count, live } => {
                    let unit = if count == 1 {
                        tr("个条目", "entry")
                    } else {
                        tr("个条目", "entries")
                    };
                    let (marker, action) = if range.is_empty() {
                        ("⌃", tr(" · 收起", " · Collapse"))
                    } else if live {
                        ("›", tr(" · 展开全部", " · Show all"))
                    } else {
                        ("›", "")
                    };
                    (marker, format!("{count} {unit}{action}"))
                }
            };
            stack = stack.child(
                div()
                    .id(("fold", token))
                    .when(matches!(fold, Fold::Entries { .. }), |el| {
                        el.font(mono_font(cx))
                            .text_color(rgb(colors.message_secondary))
                    })
                    .flex()
                    .items_center()
                    .pl(px(ACTIVITY_PADDING))
                    .child(activity_marker(Symbol(marker), &frame.clock, cx))
                    .opacity(opacity)
                    .cursor_pointer()
                    .text_size(type_size(13.))
                    .line_height(type_size(ACTIVITY_HEIGHT))
                    .when(matches!(fold, Fold::Middle(_)), |el| {
                        el.text_color(rgb(colors.activity_detail))
                    })
                    .hover(|s| s.text_color(rgb(colors.message)))
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(chat) = s.chats.get_mut(&key) {
                            chat.toggle_fold(token);
                            cx.notify();
                        }
                    })),
            );
            transcript = transcript.child(stack);
            continue;
        }
        let item = &items[i];
        if chat.remote.is_some() && !matches!(item, Item::User(_)) {
            // Remote text is never a local Markdown, file or log capability.
            for (offset, entry) in items[range.clone()].iter().enumerate() {
                if let Item::Tool { label, detail, .. } = entry
                    && let (Some(occurrence), Some(media)) = (&detail.remote, &chat.media)
                {
                    let at = i + offset;
                    let token = chat.transcript.index.token(at);
                    let open = preview.clone();
                    stack = stack.child(
                        div()
                            .id(("remote-tool", token))
                            .cursor_pointer()
                            .text_size(type_size(13.))
                            .text_color(rgb(colors.message_secondary))
                            .hover(|d| d.text_color(rgb(colors.message)))
                            .child(format!("{}  ›  {}", label, tr("预览", "Preview")))
                            .on_click(move |_, w, cx| open(token, true, w, cx)),
                    );
                    if label == "Image" && detail.succeeded {
                        stack = stack.child(crate::ui::remote_thumbnail(
                            key,
                            token,
                            chat.transcript.index.source(at),
                            media,
                            occurrence,
                            window,
                            cx,
                        ));
                    }
                    continue;
                }
                let body = match entry {
                    Item::Tool { label, .. } => label.as_str(),
                    _ => text(entry),
                };
                let line = base::SelectableText::new(("remote-text", i + offset), body.to_owned())
                    .document_order((i + offset) as u64);
                stack = stack.child(
                    div()
                        .cursor_text()
                        .when(!matches!(entry, Item::Answer(_)), |d| {
                            d.text_color(rgb(colors.message_secondary))
                                .text_size(type_size(13.))
                        })
                        .child(line),
                );
            }
            transcript = transcript.child(stack);
            continue;
        }
        match item {
            Item::Btw(BtwExchange {
                question: message, ..
            })
            | Item::User(message)
            | Item::Skill { message, .. } => {
                let files = if matches!(item, Item::User(_)) {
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
                let copy_body = body.clone();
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
                        el.child(div().cursor_text().child(
                            base::SelectableText::new("message", body).document_order(i as u64),
                        ))
                    });
                stack = stack.child(h_flex().justify_end().child(bubble.child(surface)));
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
                                &chat.session.info.cwd,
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
                command_log,
                label,
                succeeded,
                summary,
            } => {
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
                        .gap(px(7.))
                        .font(mono_font(cx))
                        .text_size(mono(cx, 13.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(rgb(if *succeeded {
                                    colors.success
                                } else {
                                    colors.error
                                }))
                                .child("↩︎"),
                        )
                        .child(
                            div()
                                .max_w(relative(0.5))
                                .truncate()
                                .text_color(rgb(colors.text))
                                .child(label.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(colors.activity_detail))
                                .child(summary.to_owned()),
                        )
                        .when_some(command_log.clone(), |row, path| {
                            row.child(
                                div()
                                    .id(("command-log", token))
                                    .cursor_pointer()
                                    .text_color(rgb(colors.activity_detail))
                                    .child(tr("查看日志", "Open log"))
                                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
                            )
                        }),
                );
            }
            Item::Progress(label) => stack = stack.child(progress(label.clone(), &frame.clock, cx)),
            Item::Status(s) => stack = stack.child(status::row(s, &frame.clock, cx)),
            Item::Notice(notice) | Item::TurnOutcome(notice) => {
                stack = stack.child(
                    div()
                        .text_center()
                        .text_size(type_size(13.))
                        .text_color(rgb(colors.message_secondary))
                        .child(notice.clone()),
                );
            }
            Item::Answer(answer) => {
                let (body, prose, icons, images) =
                    window.with_element_namespace(("reply-body", key), |window| {
                        window.with_element_namespace(token, |window| {
                            let body = shared_body("source", &answer.text, window);
                            let prose = rich::prose(body.clone(), "tex", window, cx);
                            let (prose, images) =
                                if !answer.unfinished && links::images::candidate(&prose) {
                                    crate::ui::ReplyImages::prepare(chat, i, prose, window, cx)
                                } else {
                                    (prose, None)
                                };
                            let (prose, icons) = links::icons::decorate(
                                prose,
                                &chat.session.info.cwd,
                                false,
                                "links",
                                window,
                                cx,
                            );
                            (body, prose, icons, images)
                        })
                    });
                let reply = reveal.reply(token, prose, window, cx);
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
                        .when_some(images.clone(), |row, images| {
                            row.on_prepaint(move |bounds, w, cx| {
                                if bounds.intersects(&w.content_mask().bounds) {
                                    images.load(key, w, cx);
                                }
                            })
                        })
                        .child(chat.markdown().view(reply, icons, images, cx)),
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
                stack = stack.child(
                    activity_row(frame, range, px(deck.width), chat, &preview, window, cx)
                        .opacity(opacity),
                );
                if let Some(gallery) = chat.gallery.render(&items[range.clone()], window, cx) {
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
        let media = chat.media.as_ref();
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
            next.listing = state.read(cx).body.clone();
        }
        pending = next.listing.is_none();
    }
    window.with_global_id(("displayed-preview", key).into(), |id, window| {
        window.with_element_state(id, |previous: Option<PreviewFrame>, _| {
            if pending
                && chat.remote.is_none()
                && let Some(mut old) = previous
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
            &chat.session.info.cwd,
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
            return code::Listing::new(&self.label, &self.fallback);
        };
        let detail = snapshot.load().unwrap_or_else(|error| {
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
        code::Listing::new(&self.label, &detail)
    }
}

// Only the visible Preview owns a job and its bounded, styled rows.
struct SnapshotBody {
    media: Option<crate::port::Media>,
    request: Arc<PreviewRequest>,
    body: Option<Rc<code::Listing>>,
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
        let remote = media.cloned().zip(detail.remote.clone());
        let task = cx.spawn(async move |this, cx| {
            let wanted = job.clone();
            let body = cx
                .background_executor()
                .spawn(async move {
                    if let Some((media, occurrence)) = remote {
                        let raw = media
                            .read(
                                occurrence,
                                e_runtime::remote_resources::ResourceKind::Preview,
                            )
                            .await
                            .and_then(|bytes| {
                                serde_json::from_slice::<e_runtime::tool_data::ToolPreview>(&bytes)
                                    .ok()
                            })
                            .and_then(|preview| preview.primary.activity_operand())
                            .and_then(|text| {
                                e_runtime::tool_data::literal_tool_text(&text, 4096, false)
                            })
                            .unwrap_or_else(|| {
                                tr("主机未提供预览", "Preview unavailable on host").into()
                            });
                        code::Listing::new(&job.label, &ToolDetail::from(raw))
                    } else {
                        job.load()
                    }
                })
                .await;
            let current = this.update(cx, |state, _| {
                let current = Arc::ptr_eq(&state.request, &wanted);
                if current {
                    state.body = Some(Rc::new(body));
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
            _task: task,
        }
    }
}

/// Full original text for copying; snapshot-backed tools load off the UI thread.
pub fn copy(item: &Item, cx: &mut App) {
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
            .spawn(async move { snapshot.load() })
            .await
            .unwrap_or(fallback);
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(body.raw)));
    })
    .detach();
}
