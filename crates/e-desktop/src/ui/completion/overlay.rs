use super::*;
use crate::motion::SlidingHighlights;
use paths::Failure;
use suggestion::highlights;

const PAD: Pixels = px(6.);

fn header_height(rem: Pixels) -> Pixels {
    (rem * 1.7).max(px(24.))
}

impl Kind {
    pub(super) fn title(self) -> &'static str {
        match self {
            Kind::Path => tr("项目文件", "Project files"),
            Kind::Command => tr("命令与技能", "Commands and skills"),
            Kind::Skill => tr("技能", "Skills"),
            Kind::Compact => tr("上下文压缩", "Compaction"),
            Kind::Model => tr("压缩模型", "Compaction model"),
        }
    }
}

impl Session {
    fn header(&self, height: Pixels, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        let detail = match self.phase {
            Phase::Searching => tr("正在搜索…", "Searching…").into(),
            Phase::Failed(Failure::Missing) => tr("找不到目录", "Directory not found").into(),
            Phase::Failed(Failure::Forbidden) => tr(
                "请使用项目内的相对路径",
                "Use a relative path inside the project",
            )
            .into(),
            Phase::Failed(Failure::Unreadable) => {
                tr("无法读取目录", "Cannot read directory").into()
            }
            Phase::Ready { partial: true, .. } => tr(
                "仅搜索了部分文件，请指定目录",
                "Partial results, narrow by folder",
            )
            .into(),
            Phase::Ready { total: 0, .. } => match self.query.kind {
                Kind::Path => tr("没有匹配的文件或目录", "No matching files or folders"),
                Kind::Model => tr(
                    "未匹配到模型，可输入 提供商/模型",
                    "No match, enter provider/model",
                ),
                Kind::Skill => tr("没有匹配的技能", "No matching skills"),
                Kind::Command | Kind::Compact => tr("没有匹配的命令", "No matching commands"),
            }
            .into(),
            Phase::Ready { total, .. } if total > self.rows.len() => {
                format!(
                    "{} / {}  ·  {total} {}",
                    self.selected + 1,
                    self.rows.len(),
                    tr("项匹配", "matches")
                )
            }
            Phase::Ready { total, .. } => format!("{} / {total}", self.selected + 1),
        };
        let color = match self.phase {
            Phase::Failed(_) => colors.error,
            Phase::Searching | Phase::Ready { partial: true, .. } => colors.warning,
            _ => colors.text_secondary,
        };
        let scope = match self.query.kind {
            Kind::Path if self.query.needle.is_empty() => tr("项目根目录", "Project root"),
            _ => self.query.kind.title(),
        };
        row()
            .h(height)
            .flex_shrink_0()
            .px(px(10.))
            .gap(px(10.))
            .text_size(type_size(12.))
            .text_color(rgb(colors.text_secondary))
            .child(div().flex_shrink_0().child(scope))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .text_color(rgb(color))
                    .child(detail),
            )
    }
}

impl Desktop {
    pub(in crate::ui) fn completion_overlay(
        &self,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Option<Deferred> {
        let editor = self.completion_editor(w, cx)?;
        let session = self.completion.active.as_ref()?;
        let colors = crate::theme::colors(cx);
        let radius = px(crate::theme::radius(cx).md.into());
        let id = self.completion.id();
        let start = session.query.range.start;
        let rows = session.rows.clone();
        let count = rows.len();
        let active = session.can_accept();
        let rem = w.rem_size();
        let header_height = header_height(rem);
        let row_height = (rem * 2.1).max(px(28.));
        let selected = session.selected;
        let scroll = session.scroll.clone();
        let mut panel = column()
            .id("composer-completion")
            .debug_selector(|| "composer-completion".into())
            .shadow_lg()
            .raised(cx)
            .p(PAD)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .on_mouse_down_out(cx.listener(move |s, _, _, cx| {
                if s.completion.id() == id {
                    s.completion.dismiss();
                    cx.notify();
                }
            }))
            .child(session.header(header_height, cx));
        if !cx.reduce_motion() {
            let progress = (session.opened.elapsed().as_secs_f32() / 0.13).min(1.);
            if progress < 1. {
                panel = panel.opacity(0.55 + 0.45 * progress);
                w.request_animation_frame();
            }
        }
        if count > 0 {
            let base = scroll.0.borrow().base_handle.clone();
            let highlights = SlidingHighlights::new(
                ("completion-highlights", id),
                active.then_some(session.selected),
                w,
            );
            let layer = highlights.paint(
                rgb(colors.hover).opacity(0.7),
                rgb(colors.active),
                radius,
                Some(base),
                true,
            );
            let needle = session.query.needle.to_lowercase();
            let select = Rc::new(cx.listener(move |s, i: &usize, w, cx| {
                if s.completion.id() == id {
                    s.accept_completion(*i, Accept::Complete, w, cx);
                }
            }));
            let list = uniform_list(("completion-rows", id), count, move |range, _, cx| {
                range
                    .map(|i| {
                        let entry = &rows[i];
                        let select = select.clone();
                        let mut item = div()
                            .id(("completion-item", i))
                            .when(i == selected, |item| {
                                item.debug_selector(|| "completion-selected".into())
                            });
                        if active {
                            let tip = entry.tooltip();
                            item = highlights
                                .item(i, item)
                                .role(Role::Button)
                                .aria_label(tip.clone())
                                .tooltip(e_native_ui::components::tooltip(tip))
                                .cursor_pointer()
                                .on_click(move |_, w, cx| {
                                    cx.stop_propagation();
                                    select(&i, w, cx);
                                });
                        }
                        item.w_full()
                            .h(row_height)
                            .flex()
                            .items_center()
                            .px(px(10.))
                            .gap(px(10.))
                            .text_color(rgb(colors.text))
                            .text_size(type_size(13.))
                            .child(
                                glyph(entry.icon(), f32::from(rem) * 0.94)
                                    .text_color(rgb(colors.text_secondary)),
                            )
                            .child(entry.content(&needle, rem, cx))
                    })
                    .collect()
            })
            .track_scroll(&scroll)
            .size_full();
            panel = panel.child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .when(!active, |list| list.opacity(0.5))
                    .child(layer)
                    .child(list),
            );
        }
        // The textarea publishes this frame's shaped caret during prepaint.
        Some(deferred(
            canvas(
                move |_, w, cx| {
                    let input = editor.read(cx);
                    let (mut caret, line) = input
                        .prepaint_caret_geometry()
                        .map(|geometry| {
                            let mut cursor = geometry.cursor_bounds().origin;
                            cursor.y += geometry.scroll_offset().y;
                            (cursor, geometry.line_height())
                        })
                        .unwrap_or((input.input_bounds().origin, rem));
                    if let Some(trigger) = input.range_to_bounds(&(start..start))
                        && (trigger.top() - caret.y).abs() < line * 0.5
                    {
                        caret.x = trigger.left();
                    }
                    let bounds = placement(
                        w.viewport_size(),
                        caret,
                        line,
                        input.input_bounds(),
                        rem,
                        row_height,
                        count,
                    );
                    let list_height = bounds.size.height - header_height - PAD * 2.;
                    let previous = scroll.0.borrow().last_item_size;
                    if active
                        && previous.is_some_and(|size| {
                            size.item.height > list_height + px(1.)
                                || (size.contents.height / count as f32 - row_height).abs() > px(1.)
                        })
                    {
                        scroll.scroll_to_item(selected, ScrollStrategy::Nearest);
                    }
                    let mut content = panel
                        .w(bounds.size.width)
                        .h(bounds.size.height)
                        .into_any_element();
                    content.prepaint_as_root(
                        bounds.origin,
                        bounds.size.map(AvailableSpace::Definite),
                        w,
                        cx,
                    );
                    content
                },
                |_, mut content, w, cx| content.paint(w, cx),
            )
            .absolute(),
        ))
    }
}

pub(super) fn placement(
    viewport: Size<Pixels>,
    caret: Point<Pixels>,
    line: Pixels,
    editor: Bounds<Pixels>,
    rem: Pixels,
    row_height: Pixels,
    count: usize,
) -> Bounds<Pixels> {
    let header = header_height(rem) + PAD * 2.;
    let desired = header + row_height * count.min(8);
    let width = (rem * 32.)
        .max(px(340.))
        .min((viewport.width - PAD * 2.).max(px(0.)));
    let mut above = (editor.top() - PAD * 2.).clamp(px(0.), viewport.height);
    let mut below = (viewport.height - editor.bottom() - PAD * 2.).clamp(px(0.), viewport.height);
    if above.max(below) < desired.min(rem * 5.) {
        above = (caret.y - PAD * 2.).clamp(px(0.), viewport.height);
        below = (viewport.height - caret.y - line - PAD * 2.).clamp(px(0.), viewport.height);
    }
    let room = above.max(below);
    let height = if room < desired && room >= header + row_height {
        header + row_height * ((room - header) / row_height).floor()
    } else {
        desired.min(room)
    };
    let y = if above >= desired || above >= below {
        above + PAD - height
    } else {
        viewport.height - PAD - below
    };
    let x = (caret.x - px(16.)).clamp(PAD, (viewport.width - width - PAD).max(PAD));
    Bounds::new(point(x, y), size(width, height))
}

fn matched(text: &str, spans: Vec<std::ops::Range<usize>>, accent: u32) -> StyledText {
    StyledText::new(text.to_owned()).with_highlights(spans.into_iter().map(|span| {
        (
            span,
            HighlightStyle {
                color: Some(rgb(accent).into()),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
        )
    }))
}

impl Suggestion {
    fn icon(&self) -> Glyph {
        match self.source {
            Source::Folder => Glyph::Folder,
            Source::File => match self
                .name()
                .rsplit_once('.')
                .map(|(_, suffix)| suffix.to_ascii_lowercase())
                .as_deref()
            {
                Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "svg") => Glyph::GalleryVerticalEnd,
                Some(
                    "rs" | "js" | "ts" | "tsx" | "py" | "go" | "cpp" | "c" | "h" | "sh" | "ps1",
                ) => Glyph::SquareTerminal,
                Some("json" | "toml" | "yaml" | "yml" | "ini") => Glyph::Settings2,
                Some("md" | "txt" | "rst") => Glyph::FileText,
                _ => Glyph::File,
            },
            Source::Skill => Glyph::BookOpen,
            Source::Model => Glyph::Bot,
            Source::Local => match self.value.as_str() {
                "/help" => Glyph::Info,
                "/settings" => Glyph::Settings,
                "/new" => Glyph::Plus,
                "/resume" => Glyph::Search,
                "/history" => Glyph::ChartNoAxesColumn,
                "/model" => Glyph::Bot,
                "/effort" => Glyph::Cpu,
                "/copy" => Glyph::Copy,
                "/btw" => Glyph::MessageSquare,
                _ => Glyph::Close,
            },
            Source::Native if self.value == "/reload" => Glyph::RefreshCw,
            Source::Native if self.value == suggestion::SKILL_PREFIX => Glyph::BookOpen,
            Source::Native | Source::Argument => Glyph::SquareTerminal,
            Source::Extension => Glyph::Asterisk,
        }
    }

    fn tooltip(&self) -> String {
        if self.description.is_empty() {
            self.value.clone()
        } else {
            format!("{}  ·  {}", self.value, self.description)
        }
    }

    fn content(&self, needle: &str, rem: Pixels, cx: &App) -> Div {
        let c = crate::theme::colors(cx);
        let primary = div().min_w_0().truncate().font_weight(FontWeight::MEDIUM);
        let secondary = div()
            .min_w_0()
            .truncate()
            .text_size(type_size(12.))
            .text_color(rgb(c.text_secondary));
        let body = row().flex_1().min_w_0().gap(px(10.));
        if matches!(self.source, Source::File | Source::Folder) {
            let name = self.name();
            let offset = self.value.trim_end_matches('/').len() - name.len();
            let parent = &self.value[..offset];
            let part = needle.rsplit('/').next().unwrap_or_default();
            let mut title = highlights(name, part);
            let mut path = vec![];
            if title.is_empty() && !part.is_empty() && !needle.contains('/') {
                for span in highlights(&self.value, needle) {
                    if span.start < offset {
                        path.push(span.start..span.end.min(offset));
                    }
                    if span.end > offset {
                        title.push(span.start.saturating_sub(offset)..span.end - offset);
                    }
                }
            }
            return body
                .child(
                    primary
                        .flex_1()
                        .text_ellipsis_middle()
                        .child(matched(name, title, c.accent)),
                )
                .when(!parent.is_empty(), |b| {
                    b.child(
                        secondary
                            .w(relative(0.48))
                            .text_ellipsis_start()
                            .child(matched(parent, path, c.accent)),
                    )
                })
                .when(self.source == Source::Folder, |b| {
                    b.child(
                        glyph(Glyph::ChevronRight, f32::from(rem) * 0.8)
                            .text_color(rgb(c.text_secondary)),
                    )
                });
        }
        let tag = match self.source {
            Source::Local => tr("本地", "Local"),
            Source::Native => "Pi",
            Source::Extension => tr("扩展", "Extension"),
            Source::Skill => tr("技能", "Skill"),
            Source::Argument => tr("参数", "Argument"),
            _ => "",
        };
        let label = if self.source == Source::Skill {
            self.name()
        } else {
            &self.value
        };
        let name = row()
            .gap(px(8.))
            .min_w_0()
            .when(!self.description.is_empty(), |name| {
                name.min_w(relative(0.32))
                    .max_w(relative(0.56))
                    .flex_shrink_0()
            })
            .child(
                primary
                    .text_ellipsis_middle()
                    .when(!self.aliases().is_empty(), |name| name.flex_shrink_0())
                    .child(matched(label, highlights(label, needle), c.accent)),
            )
            .when(!self.aliases().is_empty(), |name| {
                let aliases = self.aliases().join("  ");
                name.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(c.text_secondary))
                        .child(matched(&aliases, highlights(&aliases, needle), c.accent)),
                )
            });
        let mut line = body.child(name);
        if !self.description.is_empty() {
            let spans = if needle.len() > 1 && self.description.to_lowercase().contains(needle) {
                highlights(&self.description, needle)
            } else {
                vec![]
            };
            line = line.child(secondary.flex_1().child(matched(
                &self.description,
                spans,
                c.accent,
            )));
        }
        line.when(!tag.is_empty(), |b| {
            b.child(
                div()
                    .ml_auto()
                    .text_size(type_size(11.))
                    .text_color(rgb(c.text_secondary))
                    .flex_shrink_0()
                    .child(tag),
            )
        })
    }
}
