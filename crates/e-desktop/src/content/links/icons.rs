use super::*;
use markdown::mdast::Node;
use std::collections::HashMap;

pub(in crate::content) struct Icons;

impl base::MarkdownPlugin for Icons {
    fn name(&self) -> &str {
        "desktop-link-icon"
    }

    fn parse(&self, node: &Node, _: &base::MarkdownParseContext<'_>) -> Option<base::MarkdownNode> {
        let Node::Image(image) = node else {
            return None;
        };
        let icon = match image.url.as_str() {
            "e:globe" => IconName::Globe,
            "e:file" => IconName::File,
            "e:folder" => IconName::Folder,
            _ => return None,
        };
        Some(base::MarkdownNode::new("desktop-link-icon", icon).text("\u{200b}"))
    }

    fn render_inline(
        &self,
        node: &base::MarkdownNode,
        _: &base::InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<base::InlineElement> {
        let unit = window.rem_size() / 16.;
        let icon = Icon::new(node.data::<IconName>()?.clone())
            .with_size(unit * 14.)
            .text_color(rgb(crate::theme::colors(cx).accent));
        Some(base::InlineElement::new(div().pr(unit * 3.).child(icon)).with_baseline(unit * 12.))
    }
}

struct Display {
    source: SharedString,
    cwd: PathBuf,
    decorated: SharedString,
    _task: Task<()>,
}

pub(in crate::content) fn decorate(
    body: SharedString,
    cwd: &Path,
    table: bool,
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> SharedString {
    if !(body.contains("://") || body.contains('[') || body.contains("www.")) {
        return body;
    }
    let state = window.use_keyed_state(id, cx, |_, _| None::<Display>);
    if state
        .read(cx)
        .as_ref()
        .is_none_or(|d| d.source != body || d.cwd != cwd)
    {
        state.update(cx, |state, cx| {
            // Do not blink existing icons off between streaming updates.
            let decorated = state
                .as_ref()
                .and_then(|previous| {
                    if previous.cwd != cwd || previous.source == previous.decorated {
                        return None;
                    }
                    let suffix = body.strip_prefix(previous.source.as_str())?;
                    Some(SharedString::from(format!(
                        "{}{suffix}",
                        previous.decorated
                    )))
                })
                .unwrap_or_else(|| body.clone());
            let input = body.clone();
            let root = cwd.to_owned();
            let task = cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { insert_icons(&input, &root, table) })
                    .await;
                let _ = this.update(cx, |state, cx| {
                    if let Some(display) = state {
                        let next = result
                            .map(SharedString::from)
                            .unwrap_or_else(|| display.source.clone());
                        if next != display.decorated {
                            display.decorated = next;
                            cx.notify();
                        }
                    }
                });
            });
            *state = Some(Display {
                source: body,
                cwd: cwd.to_owned(),
                decorated,
                _task: task,
            });
        });
    }
    state.read(cx).as_ref().unwrap().decorated.clone()
}

// Keep TextView's native link marks, wrapping, hit testing and selection. Only
// decorate the display copy, and leave table source for its nested TextView.
fn insert_icons(body: &str, cwd: &Path, table: bool) -> Option<String> {
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    options.constructs.html_flow = false;
    options.constructs.html_text = false;
    let doc = markdown::to_mdast(body, &options).ok()?;
    let mut definitions = HashMap::new();
    let mut links = Vec::new();
    let mut pending = vec![&doc];
    while let Some(node) = pending.pop() {
        match node {
            Node::Table(_) if !table => continue,
            Node::Definition(def) => {
                definitions.entry(&def.identifier).or_insert(&def.url);
            }
            Node::Link(_) | Node::LinkReference(_) => links.push(node),
            _ => {
                if let Some(children) = node.children() {
                    pending.extend(children.iter().rev());
                }
            }
        }
    }
    let mut icons = HashMap::new();
    let mut display = String::new();
    let mut start = 0;
    for node in links {
        let url = match node {
            Node::Link(link) => &link.url,
            Node::LinkReference(link) => {
                let Some(url) = definitions.get(&link.identifier) else {
                    continue;
                };
                *url
            }
            _ => unreachable!(),
        };
        let marker = icons.entry(url).or_insert_with(|| match resolve(url, cwd) {
            Some(Target::Web(_)) => "![](e:globe)",
            Some(Target::File(..)) => "![](e:file)",
            Some(Target::Folder(_)) => "![](e:folder)",
            None => "",
        });
        if marker.is_empty() {
            continue;
        }
        let offset = node.position()?.start.offset;
        let inline = matches!(node, Node::Link(_)) && body[offset..].starts_with('[');
        let at = offset + usize::from(inline);
        display.push_str(&body[start..at]);
        display.push_str(marker);
        if !inline {
            display.push(' ');
        }
        start = at;
    }
    if display.is_empty() {
        return None;
    }
    display.push_str(&body[start..]);
    Some(display)
}
