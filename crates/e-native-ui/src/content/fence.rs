use std::{collections::VecDeque, rc::Rc};
use yummy_gpui::kit::{
    component::{h_flex, v_flex},
    *,
};

use super::{code, mono_font, type_size};
use crate::typography::code_size;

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
struct Fence {
    language: SharedString,
    raw: SharedString,
    display: SharedString,
    spans: Rc<code::Spans>,
    parse: Option<Task<()>>,
}

pub(super) fn fence(
    id: gpui::ElementId,
    language: &str,
    body: &str,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let view = window.use_keyed_state(id, cx, |_, _| Fence::default());
    let language = language.split_whitespace().next().unwrap_or_default();
    if view.read(cx).language != language || view.read(cx).raw != body {
        view.update(cx, |state, cx| {
            state.raw = body.to_owned().into();
            let display: SharedString = if body.contains(['\r', '\t']) {
                body.replace("\r\n", "\n").replace('\t', "    ").into()
            } else {
                state.raw.clone()
            };
            if state.language != language || !display.starts_with(state.display.as_str()) {
                state.spans = Rc::default();
            }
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

impl Render for Fence {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .child(
                        base::SelectableText::new("code", self.display.clone())
                            .highlights(code::styled(&self.spans, crate::theme::is_light(cx))),
                    ),
            );
        super::controls::block_copy(
            "code-block",
            super::Glyph::Code,
            cx.global::<super::Labels>().copy_code,
            self.raw.clone(),
            block,
        )
    }
}
