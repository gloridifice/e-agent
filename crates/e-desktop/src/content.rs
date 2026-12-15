mod chart;
mod code;
mod controls;
mod fence;
mod graphics;
pub(crate) mod links;
mod mermaid;
mod reveal;
mod rich;
mod rows;
pub use rows::{Row, rows};
mod send;
pub(crate) use reveal::Reveal;
pub(crate) use send::BubbleFrame;
pub(crate) use send::SendFlight;

use std::{rc::Rc, sync::Arc};

use yummy_gpui::kit::{
    assets::IconName,
    component::{Icon, Sizable, h_flex, tooltip::Tooltip, v_flex},
    prelude::FluentBuilder,
    *,
};

use crate::i18n::tr;
use crate::port::{Item, Section, Snapshot, ToolDetail};
use crate::ui::Surface;

type Preview = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;
use crate::typography::{code_size, mono, mono_font, text as type_size};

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
        Item::User(_) => tr("用户消息", "User message"),
        Item::Skill { .. } => tr("技能调用", "Skill invocation"),
        Item::Answer(_) => tr("助手回复", "Assistant reply"),
        Item::Thinking(_) => tr("思考过程", "Thinking"),
        Item::Notice(_) | Item::TurnOutcome(_) => tr("提示", "Notice"),
        Item::ChildResult { .. } => tr("子任务", "Subtask"),
        Item::Tool { label, .. } => {
            return code::heading(
                &label[..label.floor_char_boundary(512)],
                crate::theme::is_light(cx),
            )
            .into_any_element();
        }
    }
    .into_any_element()
}

pub fn text(item: &Item) -> &str {
    match item {
        Item::User(s)
        | Item::Answer(crate::port::Answer { text: s, .. })
        | Item::Thinking(s)
        | Item::Notice(s)
        | Item::TurnOutcome(s) => s,
        Item::Skill { original, .. } => original,
        Item::ChildResult { summary, .. } => summary,
        Item::Tool { detail, .. } => &detail.raw,
    }
}

fn shared_body(
    id: impl Into<ElementId>,
    text: &str,
    window: &mut Window,
    cx: &mut App,
) -> SharedString {
    let state = window.use_keyed_state(id, cx, |_, _| SharedString::from(text.to_owned()));
    if state.read(cx).as_str() != text {
        state.update(cx, |body, _| *body = text.to_owned().into());
    }
    state.read(cx).clone()
}

fn markdown(view: base::TextView, cwd: &std::path::Path, cx: &App) -> base::TextView {
    let cwd = Arc::from(cwd);
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let style = base::TextViewStyle::from_theme(&base::Theme::global(cx))
        .with_foreground(rgb(colors.message).into())
        .with_muted_foreground(rgb(colors.message_secondary).into())
        .with_link(rgb(colors.link).into())
        .with_paragraph_gap(rems(0.55))
        .with_border(rgb(colors.activity_detail).opacity(0.30).into())
        .with_table(
            StyleRefinement::default()
                .border_0()
                .bg(transparent_black())
                .rounded(px(radius.md.into())),
        )
        .with_table_head(
            StyleRefinement::default()
                .bg(rgb(colors.surface))
                .rounded(px(radius.md.into()))
                .border_b_0()
                .font_weight(FontWeight::SEMIBOLD),
        )
        .with_table_cell(
            StyleRefinement::default()
                .border_color(transparent_black())
                .pl(px(10.))
                .pr(px(30.))
                .py(px(5.)),
        )
        .with_table_row_hover(transparent_black())
        .with_code_background(rgb(colors.background).into())
        .with_code_block(
            StyleRefinement::default()
                .rounded(px(radius.md.into()))
                .font(mono_font(cx))
                .text_size(code_size(cx, 13.))
                .line_height(code_size(cx, 22.)),
        )
        .with_inline_code_style(
            StyleRefinement::default()
                .font(mono_font(cx))
                .text_size(mono(cx, 13.))
                .text_color(rgb(colors.accent))
                .bg(rgb(colors.hover).opacity(0.55))
                .px(px(4.))
                .rounded(px(radius.xs.into())),
        );
    view.style(style)
        .markdown_extensions(rich::extensions(Arc::clone(&cwd)))
        .link_tooltip(links::tooltip)
        .shared_code_block_highlighter(code::fences(crate::theme::is_light(cx)))
        .scrollable(false)
        .selectable(true)
        .markdown_raw_html(false)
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

const ACTIVITY_GROUP_MARGIN: f32 = 8.;
const ACTIVITY_PADDING: f32 = 5.;
const ACTIVITY_HEIGHT: f32 = 20.;

fn activity_marker(symbol: &'static str, cx: &App) -> Div {
    div()
        .w(mono(cx, 14.))
        .mr(px(4.))
        .flex_none()
        .text_center()
        .child(symbol)
}

fn activity_row(
    reveal: &Reveal,
    first: usize,
    items: &[Item],
    selected: Option<usize>,
    preview: &Preview,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    let mut row = h_flex()
        .min_w_0()
        .flex_wrap()
        .font(mono_font(cx))
        .text_size(mono(cx, 13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT));
    let active = items
        .iter()
        .any(|item| matches!(item, Item::Tool { timing, .. } if timing.active()));
    let duration = match items {
        [Item::Tool { label, timing, .. }] if !foldable_file(label) => timing.elapsed(),
        _ => None,
    };
    for (offset, item) in items.iter().enumerate() {
        let index = first + offset;
        let excerpt;
        let (verb, arg) = match item {
            Item::Thinking(body) => {
                excerpt = window.with_element_namespace(("thinking", reveal.key), |window| {
                    rich::thinking_excerpt(body, index, window)
                });
                (tr("思考", "Thinking"), excerpt.as_ref())
            }
            Item::Tool { label, .. } => tool_parts(label),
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
        row = row.child(
            reveal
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
                .text_color(ink(colors.activity, colors.message))
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .when(offset == 0, |this| {
                    if active {
                        return this.child(
                            crate::ui::status_icon(crate::port::Status::Working, cx).mr(px(4.)),
                        );
                    }
                    this.child(activity_marker("•", cx))
                })
                .child(
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .text_color(ink(colors.activity_detail, colors.message_secondary))
                        .child(reveal.label(("verb", index), verb.to_owned(), window, cx)),
                )
                .when(!operand.is_empty(), |this| {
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
                .when(offset + 1 < items.len(), |this| {
                    this.child(div().flex_none().child(";"))
                }),
        );
    }
    if let Some(duration) = duration {
        row = row.flex_nowrap().w_full().child(
            div()
                .flex_none()
                .ml(px(8.))
                .text_color(rgb(colors.activity_detail))
                .child(format!("{:.1}s", duration.as_secs_f64())),
        );
    }
    row
}

pub fn transcript(
    reveal: &Reveal,
    chat: &crate::desktop::Chat,
    rows: &[Row],
    thumbnails: bool,
    flight: Option<&BubbleFrame>,
    window: &mut Window,
    cx: &mut Context<crate::desktop::Desktop>,
) -> AnyElement {
    let colors = crate::theme::colors(cx);
    let radius = crate::theme::radius(cx);
    zone!("Content.Transcript");
    let items = &chat.items;
    let selected = chat.prefs.selected;
    let key = reveal.key;
    let view = cx.weak_entity();
    let preview: Preview = Rc::new(move |index, force, _, cx| {
        let _ = view.update(cx, |s, cx| {
            if let Some(chat) = s.chats.get_mut(&key) {
                chat.select(index, force);
                chat.manual_preview = Some(index);
                cx.notify();
            }
        });
    });
    let mut stack = v_flex()
        .id(("transcript", rows.first().map_or(0, |row| row.items.start)))
        .w_full()
        .min_w_0()
        .flex_none()
        .text_size(type_size(15.))
        .text_color(rgb(colors.message))
        .line_height(type_size(27.));
    for row in rows {
        let range = &row.items;
        let i = range.start;
        let local = chat
            .fold_motion
            .as_ref()
            .and_then(|(changed, at)| (changed.start == i || changed.contains(&i)).then_some(*at));
        let opacity = 0.60 + 0.40 * crate::ui::entrance(local, 150., window, cx);
        if let Some(count) = row.fold {
            let (marker, label) = if range.is_empty() {
                ("⌃", tr("收起", "Collapse").to_owned())
            } else {
                (
                    "…",
                    format!("{} {count} {}", tr("展开", "Show"), tr("行", "more")),
                )
            };
            stack = stack.child(
                div()
                    .id(("fold", i))
                    .flex()
                    .items_center()
                    .pl(px(ACTIVITY_PADDING))
                    .child(activity_marker(marker, cx))
                    .opacity(opacity)
                    .cursor_pointer()
                    .text_size(type_size(13.))
                    .line_height(type_size(ACTIVITY_HEIGHT))
                    .text_color(rgb(colors.activity_detail))
                    .hover(|s| s.text_color(rgb(colors.message)))
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(chat) = s.chats.get_mut(&key) {
                            chat.toggle_fold(i);
                            cx.notify();
                        }
                    })),
            );
            continue;
        }
        let item = &items[i];
        match item {
            Item::User(message) | Item::Skill { message, .. } => {
                let files = if matches!(item, Item::User(_)) {
                    crate::attachments::split(message).and_then(|(body, mapping)| {
                        chat.sent_files.get(mapping).map(|cards| (body, cards))
                    })
                } else {
                    None
                };
                let message = files.map_or(message.as_str(), |(body, _)| body);
                let body = shared_body(format!("message:{key}:{i}"), message, window, cx);
                let bubble =
                    div()
                        .id(("bubble", i))
                        .max_w(relative(0.88))
                        .min_w_0()
                        .px(px(18.))
                        .py(px(13.))
                        .rounded(px(radius.xxl.into()))
                        .rounded_br(px(radius.md.into()))
                        .bg(rgb(colors.message_user))
                        .inset_stroke(cx)
                        .text_color(rgb(colors.message_user_text))
                        .when_some(flight.filter(|frame| frame.index == i), |el, frame| {
                            el.relative()
                                .top(px(32. * (1. - frame.progress)))
                                .opacity(frame.progress)
                        })
                        .when_some(
                            match item {
                                Item::Skill { name, .. } => Some(name),
                                _ => None,
                            },
                            |el, name| {
                                el.child(
                                    target(i, &preview)
                                        .text_size(type_size(13.))
                                        .text_color(rgb(colors.message_secondary))
                                        .child(format!("[skill] {name}")),
                                )
                            },
                        )
                        .when_some(files, |el, (_, cards)| {
                            el.child(window.with_element_namespace(
                                format!("sent-files:{key}:{i}"),
                                |window| crate::ui::sent_cards(cards, thumbnails, window, cx),
                            ))
                        })
                        .when(!message.is_empty(), |el| {
                            el.child(div().cursor_text().child(
                                base::SelectableText::new("message", body).document_order(i as u64),
                            ))
                        });
                stack = stack.child(
                    h_flex()
                        .justify_end()
                        .when(i > 0, |this| this.mt(px(16.)))
                        .when(i + 1 < items.len(), |this| this.mb(px(12.)))
                        .child(bubble),
                );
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
                        .my(px(6.))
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
                                    .id(("command-log", i))
                                    .cursor_pointer()
                                    .text_color(rgb(colors.activity_detail))
                                    .child(tr("查看日志", "Open log"))
                                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
                            )
                        }),
                );
            }
            Item::Notice(notice) | Item::TurnOutcome(notice) => {
                stack = stack.child(
                    div()
                        .my(px(8.))
                        .text_center()
                        .text_size(type_size(13.))
                        .text_color(rgb(colors.message_secondary))
                        .child(notice.clone()),
                );
            }
            Item::Answer(answer) => {
                let body = shared_body(format!("reply:{key}:{i}"), &answer.text, window, cx);
                let prose = rich::prose(body.clone(), format!("tex:{key}:{i}"), window, cx);
                let cwd = &chat.info.cwd;
                let (prose, icons) = links::icons::decorate(
                    prose,
                    cwd,
                    false,
                    format!("links:{key}:{i}"),
                    window,
                    cx,
                );
                let reply = reveal.reply(i, prose, window, cx);
                stack = stack.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .child(markdown(reply, cwd, cx).plugin(icons)),
                );
                if matches!(
                    items.get(i + 1),
                    None | Some(
                        Item::User(_)
                            | Item::Skill { .. }
                            | Item::Notice(_)
                            | Item::TurnOutcome(_)
                            | Item::ChildResult { .. }
                    )
                ) {
                    stack = stack.child(
                        h_flex()
                            .gap(px(4.))
                            .mt(px(4.))
                            .child(controls::copy(key, i, body, window, cx))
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
            }
            Item::Thinking(_) | Item::Tool { .. } => {
                let margin = |neighbor: Option<&Item>, prose_gap: f32| match neighbor {
                    Some(Item::Thinking(_) | Item::Tool { .. }) => 0.,
                    Some(Item::Answer(_)) => prose_gap + ACTIVITY_GROUP_MARGIN,
                    _ => ACTIVITY_GROUP_MARGIN,
                };
                let visible =
                    |item: &&Item| !matches!(item, Item::Thinking(s) if s.trim().is_empty());
                let before = items[..i].iter().rev().find(visible);
                let after = items[range.end..].iter().find(visible);
                stack = stack.child(
                    activity_row(
                        reveal,
                        i,
                        &items[range.clone()],
                        selected,
                        &preview,
                        window,
                        cx,
                    )
                    .opacity(opacity)
                    .mt(px(margin(before, 6.)))
                    .mb(px(margin(after, 8.))),
                );
                if let Some(gallery) = chat.gallery.render(&items[range.clone()], window, cx) {
                    stack = stack.child(gallery);
                }
            }
        }
    }
    stack.into_any_element()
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
        if !matches!(
            verb.to_ascii_lowercase().as_str(),
            "read" | "读取" | "read_file" | "readfile" | "view" | "view_file"
        ) {
            return None;
        }
        let operand = operand.trim_start();
        if operand.is_empty() {
            detail.raw.rsplit_once(" · ").map_or("", |(path, _)| path)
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
    pub path: Option<String>,
    pub scroll: ScrollHandle,
    listing: Option<Rc<code::Listing>>,
}

pub(crate) fn preview_frame(
    key: u64,
    chat: &crate::desktop::Chat,
    window: &mut Window,
    cx: &mut App,
) -> PreviewFrame {
    let index = chat.prefs.selected;
    let item = index.and_then(|i| chat.items.get(i));
    let path = item
        .filter(|_| chat.manual_preview != index)
        .and_then(|i| restored_read(i, &chat.info.cwd));
    let mut next = PreviewFrame {
        index,
        path,
        scroll: chat.detail.clone(),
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
        let state = window.use_keyed_state(("tool-snapshot", key), cx, |window, cx| {
            SnapshotBody::start(label, detail, snapshot, window, cx)
        });
        if !state.read(cx).request.matches(label, detail, snapshot) {
            state.update(cx, |state, cx| {
                *state = SnapshotBody::start(label, detail, snapshot, window, cx);
            });
        }
        next.listing = state.read(cx).body.clone();
        pending = next.listing.is_none();
    }
    window.with_global_id(("displayed-preview", key).into(), |id, window| {
        window.with_element_state(id, |previous: Option<PreviewFrame>, _| {
            if pending
                && let Some(old) = previous
                && old.index.is_some_and(|i| i < chat.items.len())
            {
                return (old.clone(), old);
            }
            (next.clone(), next)
        })
    })
}

pub(crate) fn detail(
    key: u64,
    item: &Item,
    cwd: &std::path::Path,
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
        _ => shared_body(("preview-body", key), text(item), window, cx),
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
        let (prose, icons) =
            links::icons::decorate(prose, cwd, false, ("preview-links", key), window, cx);
        container.child(
            markdown(
                base::TextView::markdown(("detail-markdown", key), prose),
                cwd,
                cx,
            )
            .plugin(icons),
        )
    } else {
        container.child(base::SelectableText::new("body", body))
    }
    .into_any_element()
}

struct PreviewRequest {
    snapshot: Option<Arc<Snapshot>>,
    label: String,
    fallback: ToolDetail,
}

impl PreviewRequest {
    fn matches(&self, label: &str, detail: &ToolDetail, snapshot: &Option<Arc<Snapshot>>) -> bool {
        self.snapshot == *snapshot
            && self.label == label
            && self.fallback.raw == Self::prefix(detail)
            && self.fallback.sections == detail.sections
    }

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
    request: Arc<PreviewRequest>,
    body: Option<Rc<code::Listing>>,
    _task: Task<()>,
}

impl SnapshotBody {
    fn start(
        label: &str,
        detail: &ToolDetail,
        snapshot: &Option<Arc<Snapshot>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let handle = window.window_handle();
        let request = Arc::new(PreviewRequest {
            snapshot: snapshot.clone(),
            label: label.to_owned(),
            fallback: ToolDetail {
                raw: PreviewRequest::prefix(detail).to_owned(),
                sections: detail.sections.clone(),
                ..Default::default()
            },
        });
        let job = request.clone();
        let task = cx.spawn(async move |this, cx| {
            let wanted = job.clone();
            let body = cx
                .background_executor()
                .spawn(async move { job.load() })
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
