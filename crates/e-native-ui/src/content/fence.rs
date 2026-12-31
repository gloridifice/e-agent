use std::{cell::RefCell, collections::VecDeque, ops::Range, rc::Rc};
use yummy_gpui::kit::base::{
    ElementExt, TextSelectionHandle, TextSelectionRegistration, TextSelectionRun,
};
use yummy_gpui::kit::{
    component::{h_flex, v_flex},
    *,
};

use super::{code, mono_font, type_size};
use crate::typography::code_size;

pub(super) fn closed(raw: &str) -> bool {
    let mut lines = raw.lines();
    let Some(opening) = lines.next().map(str::trim_start) else {
        return false;
    };
    let Some(fence @ ('`' | '~')) = opening.chars().next() else {
        return false;
    };
    let count = opening.chars().take_while(|&c| c == fence).count();
    count >= 3
        && lines
            .next_back()
            .map(str::trim)
            .is_some_and(|end| end.len() >= count && end.chars().all(|c| c == fence))
}

pub(super) fn highlight(language: &str, body: &str) -> code::Spans {
    use e_frontend::syntax::{Role::*, SyntaxHint, highlight, normalize_token};
    zone!("Content.FenceHighlight");
    if body.len() > code::MAX_BYTES {
        return vec![];
    }
    let language = match normalize_token(language) {
        "typescript" => "js",
        token if token.eq_ignore_ascii_case("txt") => return vec![],
        token => token,
    };
    let lines = body.split('\n').collect::<Vec<_>>();
    let Ok(rows) = highlight(&lines, SyntaxHint::Token(language)) else {
        return code::highlight(body);
    };
    let mut offset = 0;
    let mut spans = vec![];
    for (line, runs) in lines.into_iter().zip(rows) {
        for (range, role) in runs {
            let color = match role {
                Text => continue,
                Comment => 0x938b99,
                Keyword => 0xffa783,
                Type => 0xffcea8,
                Function => 0xe6b6d2,
                Constant | Escape => 0xc4b1f1,
                String => 0xbbca9f,
                Attribute => 0xa6c9d8,
                Invalid => 0xef949b,
            };
            spans.push((
                offset + range.start..offset + range.end,
                HighlightStyle {
                    color: Some(rgb(color).into()),
                    ..Default::default()
                },
            ));
        }
        offset += line.len() + 1;
    }
    spans
}
#[derive(Default)]
struct RecentFences(VecDeque<(SharedString, SharedString, Rc<code::Spans>)>);

impl Global for RecentFences {}

#[derive(Default)]
pub struct Fence {
    language: SharedString,
    graph_source: bool,
    raw: SharedString,
    display: SharedString,
    spans: Rc<code::Spans>,
    parse: Option<Task<()>>,
    selected: Rc<RefCell<Option<Range<usize>>>>,
    highlight: Option<(Range<usize>, Hsla)>,
    reveal: Option<Reveal>,
}

type Reveal = Box<dyn FnOnce(Bounds<Pixels>, &mut Window, &mut App)>;

impl Fence {
    pub fn text(&self) -> &str {
        &self.display
    }

    pub fn selected_range(&self) -> Option<Range<usize>> {
        self.selected.borrow().clone()
    }

    pub fn highlight(
        &mut self,
        range: Range<usize>,
        color: Hsla,
        reveal: Reveal,
        cx: &mut Context<Self>,
    ) {
        self.highlight = Some((range, color));
        self.reveal = Some(reveal);
        cx.notify();
    }

    pub fn clear_highlight(&mut self, cx: &mut Context<Self>) {
        self.highlight = None;
        self.reveal = None;
        cx.notify();
    }
}

pub(super) fn fence(
    id: gpui::ElementId,
    language: &str,
    body: &str,
    graph_source: bool,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Fence> {
    let view = window.use_keyed_state(id, cx, |_, _| Fence::default());
    let language = language.split_whitespace().next().unwrap_or_default();
    if view.read(cx).language != language
        || view.read(cx).raw != body
        || view.read(cx).graph_source != graph_source
    {
        view.update(cx, |state, cx| {
            state.selected.borrow_mut().take();
            state.highlight = None;
            state.reveal = None;
            state.raw = body.to_owned().into();
            let display: SharedString = if body.contains(['\r', '\t']) {
                body.replace("\r\n", "\n").replace('\t', "    ").into()
            } else {
                state.raw.clone()
            };
            if state.language != language || !display.starts_with(state.display.as_str()) {
                state.spans = Rc::default();
            }
            state.graph_source = graph_source;
            state.language = language.to_owned().into();
            state.display = display.clone();
            let language = state.language.clone();
            let cache = cx.default_global::<RecentFences>();
            if let Some((_, _, spans)) = cache
                .0
                .iter()
                .rev()
                .find(|(lang, text, _)| *lang == language && *text == display)
            {
                state.parse = None;
                state.spans = spans.clone();
                return;
            }
            state.parse = (display.len() <= code::MAX_BYTES).then(|| {
                cx.spawn(async move |view, cx| {
                    let spans = cx
                        .background_executor()
                        .spawn(async move { highlight(&language, &display) })
                        .await;
                    let _ = view.update(cx, |state, cx| {
                        state.spans = Rc::new(spans);
                        if state.language.len() <= 64
                            && state.display.len() <= 4096
                            && state.spans.len() <= 128
                        {
                            let cache = cx.default_global::<RecentFences>();
                            if cache.0.len() >= 64 {
                                cache.0.pop_front();
                            }
                            cache.0.push_back((
                                state.language.clone(),
                                state.display.clone(),
                                state.spans.clone(),
                            ));
                        }
                        cx.notify();
                    });
                })
            });
        });
    }
    view
}

fn background(layout: &TextLayout, range: Range<usize>, color: Hsla, w: &mut Window) {
    let (Some(a), Some(b)) = (
        layout.position_for_index(range.start),
        layout.position_for_index(range.end),
    ) else {
        return;
    };
    let bounds = layout.bounds();
    let h = layout.line_height();
    let mut paint = |a, b| w.paint_quad(fill(Bounds::from_corners(a, b), color));
    if a.y == b.y {
        paint(a, point(b.x, b.y + h));
    } else {
        paint(a, point(bounds.right(), a.y + h));
        if a.y + h < b.y {
            paint(point(bounds.left(), a.y + h), point(bounds.right(), b.y));
        }
        paint(point(bounds.left(), b.y), point(b.x, b.y + h));
    }
}

impl Fence {
    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // Keep the projected UTF-8 range from the same run used for painting and copy.
        let participant = window.use_keyed_state("code-selection", cx, |w, cx| {
            let handle = TextSelectionHandle::new("", cx);
            let refresh = handle.refresh_window_on_change(w, cx);
            (handle, refresh)
        });
        let handle = participant.read(cx).0.clone();
        let text = self.display.clone();
        let styled = StyledText::new(text.clone())
            .with_highlights(code::styled(&self.spans, crate::theme::is_light(cx)));
        let layout = styled.layout().clone();
        let reveal_layout = layout.clone();
        let selected = self.selected.clone();
        let highlight = self.highlight.clone();
        let reveal = self
            .reveal
            .take()
            .zip(highlight.as_ref().map(|(r, _)| r.start));
        div()
            .relative()
            .w_full()
            .child(
                canvas(
                    move |bounds, w, cx| {
                        let hit = w.insert_hitbox(bounds, HitboxBehavior::Normal);
                        let registration = TextSelectionRegistration::new(hit, bounds)
                            .with_text_bounds(vec![bounds])
                            .with_rendered_element(&handle, w, cx);
                        handle.register(registration, w, cx);
                        handle
                    },
                    move |_, handle, w, cx| {
                        let run = TextSelectionRun::new(text, layout.clone(), layout.bounds());
                        let projection = handle.update_runs(&[run], cx);
                        let range = projection.ranges()[0].clone();
                        if *selected.borrow() != range {
                            selected.replace(range.clone());
                            w.refresh();
                        }
                        if let Some((range, color)) = highlight {
                            background(&layout, range, color, w);
                        }
                        if let Some(range) = range {
                            background(
                                &layout,
                                range,
                                base::Theme::global(cx).tokens.colors.selection,
                                w,
                            );
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(styled)
            .on_prepaint(move |bounds, w, cx| {
                if let Some((reveal, at)) = reveal
                    && let Some(p) = reveal_layout.position_for_index(at)
                {
                    let line = Bounds::new(
                        point(bounds.left(), p.y),
                        size(bounds.size.width, reveal_layout.line_height()),
                    );
                    w.request_autoscroll(line);
                    reveal(line, w, cx);
                }
            })
    }
}

impl Render for Fence {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.body(window, cx);
        let body = if self.graph_source {
            div()
                .id("graph-source")
                .w_full()
                .max_h(px(260.))
                .overflow_y_scroll()
                .child(body)
                .into_any_element()
        } else {
            body.into_any_element()
        };
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let block = v_flex()
            .w_full()
            .min_w_0()
            .flex_none()
            .overflow_hidden()
            .rounded(px(radius.md.into()))
            .bg(rgb(colors.background))
            .child(
                h_flex()
                    .w_full()
                    .pl(px(14.))
                    .pr(px(34.))
                    .min_h(type_size(34.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(type_size(12.))
                            .text_color(rgb(colors.message_secondary))
                            .child(if self.language.is_empty() {
                                (cx.global::<super::Labels>().code)().into()
                            } else {
                                self.language.clone()
                            }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(14.))
                    .pb(px(12.))
                    .font(mono_font(cx))
                    .text_size(code_size(cx, 13.))
                    .line_height(code_size(cx, 22.))
                    .text_color(rgb(colors.message))
                    .child(body),
            );
        if self.graph_source {
            return block.into_any_element();
        }
        super::controls::block_copy(
            "code-block",
            super::Glyph::Code,
            cx.global::<super::Labels>().copy_code,
            self.raw.clone(),
            block,
        )
        .into_any_element()
    }
}
