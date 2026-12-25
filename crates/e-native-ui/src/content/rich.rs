use super::{graphics::Graphic, *};
use base::{MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use markdown::mdast::Node;
use std::sync::LazyLock;

/// The same host handles the outer document and nested table views. Markdown
/// destinations are display data, never authority to fetch or open a resource.
pub trait Host: Clone + Send + Sync + 'static {
    fn links(&self, view: base::TextView) -> base::TextView {
        view
    }

    fn html_component(
        &self,
        _id: ElementId,
        _source: SharedString,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    fn table_pending(&self) {}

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
        let extensions = block_extensions(Block {
            host: host.clone(),
            components: true,
        })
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

fn block_extensions(block: Block<impl Host>) -> MarkdownExtensions {
    MarkdownExtensions::default()
        .raw_html(false)
        .plugin(block)
        .plugin(InlineMath)
}

fn inner_extensions() -> MarkdownExtensions {
    static INNER: LazyLock<MarkdownExtensions> = LazyLock::new(|| {
        block_extensions(Block {
            host: (),
            components: false,
        })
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
        let state = window.use_keyed_state(("table", offset), cx, |_, cx| {
            base::TextViewState::markdown("", cx)
        });
        state.update(cx, |state, cx| state.set_text(&display, cx));
        if !display.is_empty() && state.read(cx).rendered_text().source().is_empty() {
            self.0.table_pending();
        }
        let table = view(
            base::TextView::new(&state).table_actions(|_, window, cx| {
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

pub(super) fn is_closed_fence(raw: &str) -> bool {
    let mut lines = raw.lines();
    let Some(opening) = lines.next().map(str::trim_start) else {
        return false;
    };
    let Some(fence @ (b'`' | b'~')) = opening.bytes().next() else {
        return false;
    };
    let count = opening.bytes().take_while(|&b| b == fence).count();
    count >= 3
        && lines
            .next_back()
            .map(str::trim)
            .is_some_and(|end| end.len() >= count && end.bytes().all(|b| b == fence))
}

fn component_tags(code: &markdown::mdast::Code) -> bool {
    let mut html = false;
    let mut component = false;
    for token in [code.lang.as_deref(), code.meta.as_deref()]
        .into_iter()
        .flatten()
        .flat_map(str::split_ascii_whitespace)
    {
        html |= token.eq_ignore_ascii_case("html");
        component |= token.eq_ignore_ascii_case("component");
    }
    html && component
}

fn eligible_component(raw: &str, body: &str) -> bool {
    body.len() <= 256 * 1024 && !body.trim().is_empty() && is_closed_fence(raw)
}

pub fn html_source(id: ElementId, body: &str, window: &mut Window, cx: &mut App) -> AnyElement {
    fence::fence(id, "html", body, window, cx).into_any_element()
}

struct HtmlComponent;
struct Block<H> {
    host: H,
    components: bool,
}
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
        let raw = cx.node_source(node)?;
        if let Node::Code(code) = node
            && component_tags(code)
        {
            let parsed = if self.components && eligible_component(raw, &code.value) {
                MarkdownNode::new(self.name(), HtmlComponent)
            } else {
                MarkdownNode::new(self.name(), Some(String::from("html")))
            };
            return Some(parsed.text(code.value.clone()).markdown(raw.to_owned()));
        }
        let (lang, body) = match node {
            Node::Code(code) => (Some(code.lang.clone().unwrap_or_default()), &code.value),
            Node::Math(math) => (None, &math.value),
            _ => return None,
        };
        if lang
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case("echart"))
            && let Some(chart) = super::chart::parse(raw, body)
        {
            return Some(
                MarkdownNode::new(self.name(), chart)
                    .text(body.clone())
                    .markdown(raw.to_owned()),
            );
        }
        Some(
            MarkdownNode::new(self.name(), lang)
                .text(body.clone())
                .markdown(raw.to_owned()),
        )
    }
    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ("fence", node.source_range().map_or(0, |range| range.start));
        if node.data::<HtmlComponent>().is_some() {
            let id = ElementId::from(id);
            return self
                .host
                .html_component(id.clone(), node.as_text().to_owned().into(), window, cx)
                .unwrap_or_else(|| html_source(id, node.as_text(), window, cx));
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
    use super::{component_tags, delimiters, eligible_component};

    #[test]
    fn html_component_requires_a_closed_bounded_fence_with_both_tokens() {
        let body = "  <p>原文</p>  ";
        for (input, expected) in [
            (format!("~~~component HTML extra\n{body}\n~~~~"), true),
            (format!("```hTmL extra CoMpOnEnT\n{body}\n```"), true),
            (format!("````html component\n{body}\n```"), false),
            (format!("```html component\n{body}"), false),
            (format!("```html component-preview\n{body}\n```"), false),
            ("```html component\n \n```".into(), false),
            (
                format!("```html component\n{}\n```", "é".repeat(128 * 1024)),
                true,
            ),
            (
                format!("```html component\n{}x\n```", "é".repeat(128 * 1024)),
                false,
            ),
        ] {
            let tree = markdown::to_mdast(&input, &markdown::ParseOptions::gfm()).unwrap();
            let markdown::mdast::Node::Code(code) = &tree.children().unwrap()[0] else {
                panic!("expected code")
            };
            assert_eq!(
                component_tags(code) && eligible_component(&input, &code.value),
                expected
            );
            if code.value.contains("原文") && expected {
                assert_eq!(code.value, body);
            }
        }
    }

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
