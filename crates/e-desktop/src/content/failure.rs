use super::*;
use crate::{desktop::Desktop, port::Key, typography::regular_font};
use unicode_segmentation::GraphemeCursor;

const LINES: usize = 3;
const SIZE: f32 = 13.;
const LINE_HEIGHT: f32 = 18.;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Plain,
    Html(Option<u16>),
}

fn html_token(text: &str) -> bool {
    fn prefix<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
        text.get(..tag.len())?
            .eq_ignore_ascii_case(tag)
            .then(|| &text[tag.len()..])
    }
    let tail = prefix(text, "<html").or_else(|| {
        let tail = prefix(text, "<!doctype")?;
        let trimmed = tail.trim_ascii_start();
        (tail.len() != trimmed.len()).then_some(())?;
        prefix(trimmed, "html")
    });
    tail.is_some_and(|s| s.starts_with(|c: char| c == '>' || c.is_ascii_whitespace()))
}

pub(super) fn classify(text: &str, code: Option<&str>) -> Kind {
    let Some((html, _)) = text
        .match_indices('<')
        .find(|(i, _)| html_token(&text[*i..]))
    else {
        return Kind::Plain;
    };
    fn status(s: &str) -> Option<u16> {
        let n = s.parse().ok()?;
        (s.len() == 3 && (100..600).contains(&n)).then_some(n)
    }
    let status = code.and_then(status).or_else(|| {
        let mut previous = "";
        let mut before_previous = "";
        for (i, word) in text[..html]
            .split(|c: char| c.is_whitespace() || ":=()[],".contains(c))
            .filter(|s| !s.is_empty())
            .enumerate()
        {
            if let Some(n) = status(word)
                && (previous.eq_ignore_ascii_case("http")
                    || previous
                        .get(..5)
                        .is_some_and(|s| s.eq_ignore_ascii_case("http/"))
                    || previous.eq_ignore_ascii_case("status")
                    || (previous.eq_ignore_ascii_case("code")
                        && before_previous.eq_ignore_ascii_case("status"))
                    || (n >= 400 && (i == 0 || previous.eq_ignore_ascii_case("error"))))
            {
                return Some(n);
            }
            before_previous = previous;
            previous = word;
        }
        None
    });
    Kind::Html(status)
}

// Shape only enough logical lines to find the start of the fourth display line.
fn folded_end(body: SharedString, width: Pixels, w: &Window, cx: &App) -> Option<usize> {
    let end = body
        .match_indices('\n')
        .nth(LINES)
        .map_or(body.len(), |(i, _)| i);
    let probe = if end < body.len() {
        body[..end].to_owned().into()
    } else {
        body.clone()
    };
    let run = TextRun {
        font: regular_font(cx),
        ..w.text_style().to_run(end)
    };
    let lines = w
        .text_system()
        .shape_text(
            probe,
            type_size(SIZE).to_pixels(w.rem_size()),
            &[run],
            Some(width),
            Some(LINES + 1),
        )
        .ok()?;
    let mut remaining = LINES;
    let mut offset = 0_usize;
    for line in lines {
        if remaining == 0 {
            return Some(offset.saturating_sub(1));
        }
        if let Some(b) = line.wrap_boundaries().get(remaining - 1) {
            let end = line.runs()[b.run_ix].glyphs[b.glyph_ix].index;
            let mut cursor = GraphemeCursor::new(end, line.text.len(), true);
            let before = if cursor.is_boundary(&line.text, 0).ok()? {
                end
            } else {
                cursor.prev_boundary(&line.text, 0).ok().flatten()?
            };
            return Some(offset + before);
        }
        remaining -= line.wrap_boundaries().len() + 1;
        offset += line.text.len() + 1;
    }
    None
}

#[derive(IntoElement)]
pub(super) struct FailureRow {
    pub body: SharedString,
    pub kind: Kind,
    pub expanded: bool,
    pub width: Pixels,
    pub key: Key,
    pub index: usize,
    pub token: usize,
    pub source: Source,
    pub view: WeakEntity<Desktop>,
}

impl RenderOnce for FailureRow {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            body,
            kind,
            expanded,
            width,
            key,
            index,
            token,
            source,
            view,
        } = self;
        let (display, foldable) = match kind {
            Kind::Plain => {
                let end = folded_end(body.clone(), width, w, cx);
                let display = match end {
                    Some(end) if !expanded => body[..end].to_owned().into(),
                    _ => body.clone(),
                };
                (display, end.is_some())
            }
            Kind::Html(status) => {
                let summary = if expanded {
                    body.clone()
                } else {
                    let label = tr(
                        "上游返回了 HTML 错误页面",
                        "Upstream returned an HTML error page",
                    );
                    match status {
                        Some(status) => format!("{label} (HTTP {status})").into(),
                        None => label.into(),
                    }
                };
                (summary, true)
            }
        };
        let colors = crate::theme::colors(cx);
        let menu = view.clone();
        let original = body.clone();
        let copy_label = || tr("复制错误原文", "Copy full error");
        v_flex()
            .id(("failure", token))
            .font(regular_font(cx))
            .w_full()
            .min_w_0()
            .text_size(type_size(SIZE))
            .line_height(type_size(LINE_HEIGHT))
            .text_color(rgb(colors.message_secondary))
            .on_mouse_up(MouseButton::Right, move |_, w, cx| {
                cx.stop_propagation();
                let _ = menu.update(cx, |s, cx| {
                    s.message_context(key, copy_label(), original.clone(), w, cx);
                });
            })
            .child(div().w_full().text_center().cursor_text().child(
                base::SelectableText::new("diagnostic", display).document_order(index as u64),
            ))
            .when(foldable, |row| {
                let label = if expanded {
                    tr("收起", "Collapse")
                } else {
                    tr("展开详情", "Show details")
                };
                row.child(
                    h_flex()
                        .justify_center()
                        .gap(px(4.))
                        .child(
                            base::Button::new("failure-toggle")
                                .accessibility_label(label)
                                .h(type_size(24.))
                                .px(px(6.))
                                .cursor_pointer()
                                .text_color(rgb(colors.accent))
                                .child(label)
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let _ = view.update(cx, |s, cx| {
                                        if let Some(chat) = s.chats.get_mut(&key) {
                                            chat.toggle_failure(source);
                                            cx.notify();
                                        }
                                    });
                                }),
                        )
                        .when(expanded, |row| {
                            row.child(controls::copy(copy_label, key, token, body, w, cx))
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, classify};

    #[test]
    fn html_summary_uses_status_outside_the_page_only() {
        for (text, code, expected) in [
            (
                "HTTP/2 403\r\n<!DOCTYPE HTML><html>",
                None,
                Kind::Html(Some(403)),
            ),
            (
                "upstream error <HTML lang=en>200 OK</HTML>",
                Some("502"),
                Kind::Html(Some(502)),
            ),
            ("<html><title>404</title></html>", None, Kind::Html(None)),
            ("Expected <html-template> after header", None, Kind::Plain),
        ] {
            assert_eq!(classify(text, code), expected);
        }
    }
}
