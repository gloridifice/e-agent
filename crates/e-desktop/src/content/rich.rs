use super::{graphics::Graphic, links::icons::Icons, *};
use base::{MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use markdown::mdast::Node;
use std::{path::Path, sync::LazyLock};

pub(crate) struct MarkdownWorkspace {
    pub(super) cwd: Option<Arc<Path>>,
    extensions: MarkdownExtensions,
    no_links: MarkdownExtensions,
}

impl MarkdownWorkspace {
    pub(crate) fn new(local_root: Option<&Path>) -> Self {
        let cwd = local_root.map(Arc::<Path>::from);
        let extensions = inner_extensions()
            .plugin(Table(cwd.clone(), None))
            .raw_html(false);
        let no_links = extensions.clone().plugin(Icons::default());
        Self {
            cwd,
            extensions,
            no_links,
        }
    }

    pub(super) fn view(
        &self,
        view: base::TextView,
        icons: Icons,
        images: Option<crate::ui::ReplyImages>,
        cx: &App,
    ) -> base::TextView {
        let extensions = if let Some(images) = images {
            inner_extensions()
                .plugin(Table(self.cwd.clone(), Some(images.clone())))
                .raw_html(false)
                .plugin(icons)
                .plugin(images)
        } else if icons.is_empty() {
            self.no_links.clone()
        } else {
            self.extensions.clone().plugin(icons)
        };
        markdown(view, self.cwd.clone(), extensions, cx)
    }
}

fn inner_extensions() -> MarkdownExtensions {
    static INNER: LazyLock<MarkdownExtensions> = LazyLock::new(|| {
        MarkdownExtensions::default()
            .plugin(Block)
            .plugin(InlineMath)
    });
    INNER.clone()
}

// Translate paired TeX escapes only in prose. Fences, code spans, link
// destinations and the original source used by Copy stay untouched.
pub(super) fn prose(
    body: SharedString,
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> SharedString {
    if !(body.contains(r"\(") || body.contains(r"\[")) {
        return body;
    }
    let cached = window.use_keyed_state(id, cx, |_, _| {
        (SharedString::default(), SharedString::default())
    });
    if cached.read(cx).0 != body {
        let display = delimiters(&body);
        cached.update(cx, |entry, _| *entry = (body, display.into()));
    }
    cached.read(cx).1.clone()
}

pub(super) fn thinking_excerpt(body: &str, index: usize, window: &mut Window) -> SharedString {
    // Bound parsing and stop invalidating the cache once the opening is stable.
    let prefix = &body[..body.floor_char_boundary(4096.min(body.len()))];
    let clipped = prefix.len() < body.len();
    let key = if clipped {
        "thinking-prefix"
    } else {
        "thinking-excerpt"
    };
    window.with_global_id((key, index).into(), |id, window| {
        window.with_element_state(id, |state: Option<(String, SharedString)>, _| {
            let cached = state
                .filter(|(source, _)| source == prefix)
                .unwrap_or_else(|| {
                    let mut text = plain_line(prefix);
                    if clipped && !text.is_empty() {
                        text.push('…');
                    }
                    (prefix.to_owned(), text.into())
                });
            (cached.1.clone(), cached)
        })
    })
}

fn plain_line(source: &str) -> String {
    let mut text = String::new();
    if let Ok(doc) = markdown::to_mdast(source, &markdown::ParseOptions::gfm()) {
        let mut pending = vec![&doc];
        while let Some(node) = pending.pop() {
            match node {
                Node::Text(s) => text.push_str(&s.value),
                Node::InlineCode(s) => text.push_str(&s.value),
                Node::Code(s) => {
                    text.push(' ');
                    text.push_str(&s.value);
                }
                Node::Image(s) => text.push_str(&s.alt),
                Node::ImageReference(s) => text.push_str(&s.alt),
                Node::Paragraph(_) | Node::Heading(_) | Node::Break(_) | Node::TableCell(_) => {
                    text.push(' ')
                }
                _ => {}
            }
            if let Some(children) = node.children() {
                pending.extend(children.iter().rev());
            }
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn delimiters(body: &str) -> String {
    zone!("Content.MarkdownDelimiters");
    let mut result = String::new();
    let mut start = 0;
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    if let Ok(doc) = markdown::to_mdast(body, &options) {
        let mut pending = vec![&doc];
        while let Some(node) = pending.pop() {
            if let Some(children) = node.children() {
                pending.extend(children.iter().rev());
            }
            let Node::Text(text) = node else { continue };
            let Some(pos) = &text.position else { continue };
            // mdast excludes the escape byte from a leading escaped character.
            let mut offset = pos.start.offset;
            if offset > start && body[..offset].ends_with('\\') {
                offset -= 1;
            }
            offset = offset.max(start);
            if offset >= pos.end.offset {
                continue;
            }
            let mut rest = &body[offset..pos.end.offset];
            while let Some((_, tail)) = rest.split_once('\\') {
                rest = tail;
                let (end, mark) = match tail.as_bytes().first() {
                    Some(b'(') => (r"\)", "$"),
                    Some(b'[') => (r"\]", "$$"),
                    Some(b'\\') => {
                        rest = &tail[1..];
                        continue;
                    }
                    _ => continue,
                };
                let begin = pos.end.offset - tail.len() - 1;
                // A standalone '=' or '-' inside display TeX splits mdast into
                // headings and paragraphs. Pair the delimiters across those nodes.
                let multiline =
                    mark == "$$" && body[..begin].rsplit('\n').next().unwrap().trim().is_empty();
                if multiline
                    && let Some((tex, _)) =
                        body[begin + 2..body.floor_char_boundary(begin + 1028)].split_once(end)
                    && tex.contains('\n')
                    && body[begin + 4 + tex.len()..]
                        .split('\n')
                        .next()
                        .unwrap()
                        .trim()
                        .is_empty()
                    && !tex.contains('`')
                    && !tex.contains("~~~")
                    && !tex.contains(r"\[")
                {
                    result.push_str(&body[start..begin]);
                    result.push_str("$$\n");
                    result.push_str(tex.trim());
                    result.push_str("\n$$");
                    start = begin + 4 + tex.len();
                    if start >= pos.end.offset {
                        break;
                    }
                    rest = &body[start..pos.end.offset];
                    continue;
                }
                let Some((tex, after)) = tail[1..].split_once(end) else {
                    continue;
                };
                result.push_str(&body[start..begin]);
                result.push_str(mark);
                result.push_str(tex);
                result.push_str(mark);
                rest = after;
                start = pos.end.offset - rest.len();
            }
        }
    }
    result.push_str(&body[start..]);
    result
}

// TextView's table_actions hook only supports a footer. Keep its native
// table layout in a nested view, without reapplying the table wrapper.
struct Table(Option<Arc<Path>>, Option<crate::ui::ReplyImages>);
impl MarkdownPlugin for Table {
    fn name(&self) -> &str {
        "desktop-table"
    }
    fn is_block(&self) -> bool {
        true
    }
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Table(_) = node else { return None };
        let raw: SharedString = cx.node_source(node)?.to_owned().into();
        Some(
            MarkdownNode::new(self.name(), raw.clone())
                .text(raw.clone())
                .markdown(raw),
        )
    }
    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let raw = node.data::<SharedString>().unwrap().clone();
        let offset = node.source_range().map_or(0, |range| range.start);
        let (display, extensions) = match self.1.as_ref().and_then(|images| images.table(&raw, cx))
        {
            Some((text, images)) => (text, inner_extensions().plugin(images)),
            None => (raw.clone(), inner_extensions()),
        };
        let (display, icons) = links::icons::decorate(
            display,
            self.0.as_deref(),
            true,
            ("table-links", offset),
            window,
            cx,
        );
        let table = markdown(
            base::TextView::markdown(("table", offset), display).table_actions(|_, window, cx| {
                // gpui-base 0.11 keys the handle by source start. This nested view
                // contains just the table, so its local start is always zero.
                let scroll = window
                    .use_keyed_state(("table-scroll", 0usize), cx, |_, _| ScrollHandle::default());
                let bark = rgb(crate::theme::colors(cx).activity_detail);
                div().relative().w_full().mt(-rems(0.25)).h(px(12.)).child(
                    base::Scrollbar::horizontal(scroll.read(cx))
                        .viewport_from_layout()
                        .mode(base::ScrollbarMode::Always)
                        .styles(|styles| {
                            styles
                                .track(|track| track.width(px(12.)))
                                .thumb(|thumb| thumb.width(px(3.)).radius(px(1.5)).bg(bark))
                        }),
                )
            }),
            self.0.clone(),
            extensions.plugin(icons),
            cx,
        );
        controls::block_copy(
            ("table-block", offset),
            Glyph::Table,
            || crate::i18n::tr("复制表格", "Copy table"),
            raw,
            div().w_full().min_w_0().pr(px(30.)).child(table),
        )
    }
}

fn formula(node: &MarkdownNode, cx: &App) -> AnyElement {
    let offset = node.source_range().map_or(0, |range| range.start);
    controls::block_copy(
        ("formula", offset),
        Glyph::Sigma,
        || crate::i18n::tr("复制公式", "Copy formula"),
        node.as_text().to_owned().into(),
        Graphic::Formula {
            source: node.as_text().to_owned().into(),
            display: true,
            preset: crate::theme::selected(cx),
        },
    )
    .into_any_element()
}

struct Block;
impl MarkdownPlugin for Block {
    fn name(&self) -> &str {
        "desktop-block"
    }
    fn is_block(&self) -> bool {
        true
    }
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        if let Node::Paragraph(p) = node
            && let [Node::InlineMath(math)] = p.children.as_slice()
            && let Some(raw) = cx.node_source(node)
            && raw.starts_with("$$")
        {
            return Some(
                MarkdownNode::new(self.name(), None::<String>)
                    .text(math.value.clone())
                    .markdown(raw.to_owned()),
            );
        }
        let (lang, body) = match node {
            Node::Code(code) => (Some(code.lang.clone().unwrap_or_default()), &code.value),
            Node::Math(math) => (None, &math.value),
            _ => return None,
        };
        if lang
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case("echart"))
        {
            let raw = cx.node_source(node)?;
            if let Some(chart) = super::chart::parse(raw, body) {
                return Some(
                    MarkdownNode::new(self.name(), chart)
                        .text(body.clone())
                        .markdown(raw.to_owned()),
                );
            }
        }
        Some(
            MarkdownNode::new(self.name(), lang)
                .text(body.clone())
                .markdown(cx.node_source(node)?.to_owned()),
        )
    }
    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ("fence", node.source_range().map_or(0, |range| range.start));
        if let Some(chart) = node.data::<super::chart::Chart>() {
            return controls::block_copy(
                id,
                Glyph::ChartNoAxesColumn,
                || crate::i18n::tr("复制图表源码", "Copy chart source"),
                node.as_text().to_owned().into(),
                chart.view(cx),
            )
            .into_any_element();
        }
        if let Some(Some(language)) = node.data::<Option<String>>() {
            if language.eq_ignore_ascii_case("mermaid") {
                let source: SharedString = node.as_text().to_owned().into();
                return controls::block_copy(
                    id,
                    Glyph::Workflow,
                    || crate::i18n::tr("复制 Mermaid 源码", "Copy Mermaid source"),
                    source.clone(),
                    Graphic::Mermaid(source, crate::theme::selected(cx)),
                )
                .into_any_element();
            }
            fence::fence(id.into(), language, node.as_text(), window, cx).into_any_element()
        } else {
            formula(node, cx)
        }
    }
}

struct InlineMath;
impl MarkdownPlugin for InlineMath {
    fn name(&self) -> &str {
        "desktop-math"
    }
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineMath(math) = node else {
            return None;
        };
        let raw = cx.node_source(node)?;
        Some(
            MarkdownNode::new(self.name(), raw.starts_with("$$"))
                .text(math.value.clone())
                .markdown(raw.to_owned()),
        )
    }
    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &base::InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<base::InlineElement> {
        Some(if node.data::<bool>() == Some(&true) {
            base::InlineElement::new(formula(node, cx))
        } else {
            Graphic::inline(node.as_text(), window, cx)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::delimiters;

    #[test]
    fn thinking_line_keeps_link_labels_and_inline_spacing_across_blocks() {
        assert_eq!(
            super::plain_line("## **检查** `a_b`\n\n先看[文件](https://example.org)，\n再验证。"),
            "检查 a_b 先看文件， 再验证。"
        );
    }

    #[test]
    fn tex_escapes_in_prose_do_not_rewrite_code_or_links() {
        let input = r"\[\sum_{k=1}^n k\]

中文 \(x^2\) `\(raw\)` [example](https://e.test/\(x\))

```text
\[raw\]
```";
        assert_eq!(
            delimiters(input),
            r"$$\sum_{k=1}^n k$$

中文 $x^2$ `\(raw\)` [example](https://e.test/\(x\))

```text
\[raw\]
```"
        );
    }
}
