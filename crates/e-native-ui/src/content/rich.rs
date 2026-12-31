use super::{graphics::Graphic, *};
use base::{MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use markdown::mdast::Node;
use std::sync::LazyLock;

pub use super::fence::Fence;

#[derive(Clone)]
pub enum BlockView {
    Code(Entity<Fence>),
    Text(Entity<base::TextViewState>),
}

/// The same host handles the outer document and nested table views. Markdown
/// destinations are display data, never authority to fetch or open a resource.
pub trait Host: Clone + Send + Sync + 'static {
    fn links(&self, view: base::TextView) -> base::TextView {
        view
    }

    fn open_svg(&self, _image: Arc<RenderImage>, _window: &mut Window, _cx: &mut App) -> bool {
        false
    }

    fn block_view(&self, _offset: usize, _view: BlockView, _cx: &mut App) {}

    fn reveal(&self, _line: Bounds<Pixels>, _window: &mut Window, _cx: &mut App) {}

    fn table_pending(&self) {}

    fn table_state(
        &self,
        _offset: usize,
        _display: &SharedString,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<Entity<base::TextViewState>> {
        None
    }

    fn table(
        &self,
        raw: SharedString,
        extensions: MarkdownExtensions,
        _offset: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> (SharedString, MarkdownExtensions) {
        (raw, extensions)
    }
}

impl Host for () {}

/// Reuse a viewer across frames to retain GPUI's Markdown parser cache.
/// `Markdown::new(())` renders without navigation or external resources.
#[derive(Clone)]
pub struct Markdown<H> {
    host: H,
    extensions: MarkdownExtensions,
}

impl<H: Host> Markdown<H> {
    pub fn new(host: H) -> Self {
        let extensions = inner_extensions()
            .plugin(Block(host.clone()))
            .plugin(Table(host.clone()));
        Self { host, extensions }
    }

    pub fn plugin(mut self, plugin: impl MarkdownPlugin) -> Self {
        self.extensions = self.extensions.plugin(plugin);
        self
    }

    pub fn view(self, text: base::TextView, cx: &App) -> base::TextView {
        view(text, &self.host, self.extensions, cx)
    }
}

fn view(
    view: base::TextView,
    host: &impl Host,
    extensions: MarkdownExtensions,
    cx: &App,
) -> base::TextView {
    let unavailable = cx.global::<Labels>().image_unavailable;
    let view = view
        .style(crate::theme::markdown_style(cx).clone())
        .markdown_extensions(extensions)
        .shared_code_block_highlighter(code::fences(crate::theme::is_light(cx)))
        .scrollable(false)
        .selectable(true)
        .on_link_click(|_, _, _, _| {})
        .w_full()
        .text_size(type_size(15.))
        .line_height(type_size(27.));
    host.links(view).image_source(move |_| {
        ImageSource::Custom(Arc::new(move |_, _| {
            Some(Err(ImageCacheError::Asset(unavailable().into())))
        }))
    })
}

fn inner_extensions() -> MarkdownExtensions {
    static INNER: LazyLock<MarkdownExtensions> = LazyLock::new(|| {
        MarkdownExtensions::default()
            .raw_html(false)
            .plugin(InlineMath)
    });
    INNER.clone()
}

// Translate paired TeX escapes only in prose. Fences, code spans, link
// destinations and the original source used by Copy stay untouched.
pub fn prose(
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

pub fn thinking_excerpt(body: &str, index: usize, window: &mut Window) -> SharedString {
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
struct Table<H>(H);
impl<H: Host> MarkdownPlugin for Table<H> {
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
        let (display, extensions) =
            self.0
                .table(raw.clone(), inner_extensions(), offset, window, cx);
        let state = self
            .0
            .table_state(offset, &display, window, cx)
            .unwrap_or_else(|| {
                window.use_keyed_state(("table", offset), cx, |_, cx| {
                    base::TextViewState::markdown("", cx)
                })
            });
        state.update(cx, |state, cx| state.set_text(&display, cx));
        if !display.is_empty() && state.read(cx).rendered_text().source().is_empty() {
            self.0.table_pending();
        }
        self.0
            .block_view(offset, BlockView::Text(state.clone()), cx);
        let host = self.0.clone();
        let table = view(
            base::TextView::new(&state)
                .on_reveal(move |line, w, cx| host.reveal(line, w, cx))
                .table_actions(|_, window, cx| {
                    // gpui-base 0.11 keys the handle by source start. This nested view
                    // contains just the table, so its local start is always zero.
                    let scroll = window.use_keyed_state(("table-scroll", 0usize), cx, |_, _| {
                        ScrollHandle::default()
                    });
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
            &self.0,
            extensions,
            cx,
        );
        controls::block_copy(
            ("table-block", offset),
            Glyph::Table,
            cx.global::<Labels>().copy_table,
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
        cx.global::<Labels>().copy_formula,
        node.as_text().to_owned().into(),
        Graphic::Formula {
            source: node.as_text().to_owned().into(),
            display: true,
            preset: crate::theme::selected(cx),
        },
    )
    .into_any_element()
}

struct Block<H>(H);
impl<H: Host> MarkdownPlugin for Block<H> {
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
        if let Node::Code(code) = node
            && let Some(raw) = cx.node_source(node)
            && svg::is_graph(code, raw)
        {
            return Some(
                MarkdownNode::new(self.name(), svg::Graph)
                    .text(code.value.clone())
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
        if node.data::<svg::Graph>().is_some() {
            return svg::view(&self.0, id.1, node.as_text(), window, cx);
        }
        if let Some(chart) = node.data::<super::chart::Chart>() {
            return controls::block_copy(
                id,
                Glyph::ChartNoAxesColumn,
                cx.global::<Labels>().copy_chart,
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
                    cx.global::<Labels>().copy_mermaid,
                    source.clone(),
                    Graphic::Mermaid(source, crate::theme::selected(cx)),
                )
                .into_any_element();
            }
            let code = fence::fence(id.into(), language, node.as_text(), false, window, cx);
            self.0.block_view(id.1, BlockView::Code(code.clone()), cx);
            code.into_any_element()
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
