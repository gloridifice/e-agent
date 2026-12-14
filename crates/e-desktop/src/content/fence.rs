use std::{sync::LazyLock, time::Duration};

use syntect::{
    easy::HighlightLines,
    highlighting::{Color, StyleModifier, Theme, ThemeItem},
    parsing::SyntaxSet,
};
use yummy_gpui::kit::{
    assets::IconName,
    component::{Icon, Sizable, h_flex, tooltip::Tooltip, v_flex},
    *,
};

use super::{MONO, MUTED, TEXT, code};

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

fn highlight(language: &str, body: &str) -> code::Spans {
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
struct Fence {
    language: SharedString,
    raw: SharedString,
    display: SharedString,
    spans: code::Spans,
    parse: Option<Task<()>>,
    reset: Option<Task<()>>,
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
                state.spans.clear();
            }
            state.language = language.to_owned().into();
            state.display = display.clone();
            state.reset = None;
            let language = state.language.clone();
            state.parse = (display.len() <= code::MAX_BYTES).then(|| {
                cx.spawn(async move |view, cx| {
                    let spans = cx
                        .background_executor()
                        .spawn(async move { highlight(&language, &display) })
                        .await;
                    let _ = view.update(cx, |state, cx| {
                        state.spans = spans;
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
        let (icon, color) = if self.reset.is_some() {
            (IconName::Check, 0xb1cf99)
        } else {
            (IconName::Copy, MUTED)
        };
        v_flex()
            .w_full()
            .min_w_0()
            .flex_none()
            .overflow_hidden()
            .rounded(px(9.))
            .bg(rgb(0x1b1a1d))
            .child(
                h_flex()
                    .w_full()
                    .pl(px(14.))
                    .pr(px(6.))
                    .h(px(34.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(if self.language.is_empty() {
                                "代码".into()
                            } else {
                                self.language.clone()
                            }),
                    )
                    .child(
                        base::Button::new("copy-code")
                            .size(px(26.))
                            .flex_none()
                            .cursor_pointer()
                            .accessibility_label("复制代码")
                            .tooltip(|window, cx| Tooltip::new("复制代码").build(window, cx))
                            .hover(|style| style.bg(rgba(0xffffff0c)))
                            .child(Icon::new(icon).with_size(px(14.)).text_color(rgb(color)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    this.raw.to_string(),
                                ));
                                this.reset = Some(cx.spawn(async |view, cx| {
                                    cx.background_executor()
                                        .timer(Duration::from_millis(950))
                                        .await;
                                    let _ = view.update(cx, |state, cx| {
                                        state.reset = None;
                                        cx.notify();
                                    });
                                }));
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(14.))
                    .pb(px(12.))
                    .font_family(MONO)
                    .text_size(px(13.))
                    .line_height(px(22.))
                    .text_color(rgb(TEXT))
                    .child(
                        base::SelectableText::new("code", self.display.clone())
                            .highlights(self.spans.iter().cloned()),
                    ),
            )
    }
}
