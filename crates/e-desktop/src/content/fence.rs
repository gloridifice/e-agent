use std::{collections::VecDeque, rc::Rc, sync::LazyLock};

use syntect::{
    easy::HighlightLines,
    highlighting::{Color, StyleModifier, Theme, ThemeItem},
    parsing::SyntaxSet,
};
use yummy_gpui::kit::{
    component::{h_flex, v_flex},
    *,
};

use super::{code, code_size, mono_font, type_size};

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static FERRA: LazyLock<Theme> = LazyLock::new(|| Theme {
    scopes: [
        ("comment", 0x938b99u32),
        ("keyword, storage, entity.name.tag", 0xffa783),
        (
            "entity.name.type, entity.name.class, support.type, storage.type",
            0xffcea8,
        ),
        (
            "entity.name.function, support.function, variable.function",
            0xe6b6d2,
        ),
        (
            "constant, variable.language, constant.character.escape",
            0xc4b1f1,
        ),
        ("string, markup.inserted", 0xbbca9f),
        ("entity.other.attribute-name, support.constant", 0xa6c9d8),
        ("markup.deleted, invalid", 0xef949b),
    ]
    .into_iter()
    .map(|(selector, value)| {
        let [_, r, g, b] = value.to_be_bytes();
        ThemeItem {
            scope: selector.parse().expect("valid Ferra scope"),
            style: StyleModifier {
                foreground: Some(Color { r, g, b, a: 255 }),
                ..Default::default()
            },
        }
    })
    .collect(),
    ..Default::default()
});

pub(super) fn highlight(language: &str, body: &str) -> code::Spans {
    zone!("Content.FenceHighlight");
    let token = language.to_ascii_lowercase();
    let token = match token.as_str() {
        "text" | "plain" | "plaintext" | "txt" | "none" => return vec![],
        "" => return code::highlight(body),
        "c++" => "cpp",
        "c#" | "csharp" => "cs",
        "bash" | "shell" | "console" | "zsh" => "sh",
        "ts" | "tsx" | "typescript" | "jsx" | "mjs" => "js",
        other => other,
    };
    let Some(syntax) = SYNTAXES.find_syntax_by_token(token) else {
        return code::highlight(body);
    };
    let mut parser = HighlightLines::new(syntax, &FERRA);
    let mut spans = Vec::new();
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        let Ok(parts) = parser.highlight_line(line, &SYNTAXES) else {
            return code::highlight(body);
        };
        for (style, part) in parts {
            let start = offset;
            offset += part.len();
            let Color { r, g, b, .. } = style.foreground;
            if style.foreground != Color::BLACK {
                spans.push((
                    start..offset,
                    HighlightStyle {
                        color: Some(rgb(u32::from_be_bytes([0, r, g, b])).into()),
                        ..Default::default()
                    },
                ));
            }
        }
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
                                crate::i18n::tr("代码", "Code").into()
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
            || crate::i18n::tr("复制代码", "Copy code"),
            self.raw.clone(),
            block,
        )
    }
}
