use super::*;
use markdown::mdast::Node;
use std::{collections::HashMap, sync::Mutex};
use unicode_segmentation::UnicodeSegmentation;

pub(super) struct Link {
    url: SharedString,
    fade: Mutex<Transition<f32>>,
}

#[derive(Clone)]
struct Part {
    link: Arc<Link>,
    icon: Option<Glyph>,
    label: SharedString,
    code: bool,
}

#[derive(Clone, Default)]
pub(in crate::content) struct Icons(Option<Arc<HashMap<usize, Part>>>);

impl Icons {
    pub(in crate::content) fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

impl base::MarkdownPlugin for Icons {
    fn name(&self) -> &str {
        "desktop-link"
    }

    fn parse(&self, node: &Node, _: &base::MarkdownParseContext<'_>) -> Option<base::MarkdownNode> {
        let Node::Image(image) = node else {
            return None;
        };
        if image.url != "e:link" {
            return None;
        }
        // A streaming TextView can parse its next text before it receives
        // the new renderer. Resolve the occurrence only at render time.
        Some(base::MarkdownNode::new(self.name(), ()).text(image.alt.clone()))
    }

    fn render_inline(
        &self,
        node: &base::MarkdownNode,
        context: &base::InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<base::InlineElement> {
        let part = self.0.as_ref()?.get(&node.source_range()?.start)?;
        let colors = crate::theme::colors(cx);
        let over = cx
            .default_global::<Hover>()
            .link
            .as_ref()
            .is_some_and(|link| Arc::ptr_eq(link, &part.link));
        let t = part.link.fade.lock().unwrap().sample(
            f32::from(over),
            150.,
            !cx.reduce_motion(),
            window,
        );
        let color = rgb(colors.link).blend(rgb(colors.link_hover).opacity(t));
        let unit = window.rem_size() / 16.;
        let link = part.link.clone();
        let mut style = context.text_style().clone();
        style.color = color.into();
        style.underline = Some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color.opacity(0.4).into()),
            ..Default::default()
        });
        if part.code {
            style.font_family = mono_font(cx).family;
        }
        let text =
            StyledText::new(part.label.clone()).with_runs(vec![style.to_run(part.label.len())]);
        let row = h_flex()
            .relative()
            .line_height(context.line_height())
            .when_some(part.icon, |row, icon| {
                row.child(
                    div()
                        .pr(unit * 3.)
                        .child(Icon::new(icon).with_size(unit * 14.).text_color(color)),
                )
            })
            .child(
                div()
                    .when(part.code, |d| d.bg(rgb(colors.hover).opacity(0.55)))
                    .child(text),
            )
            .child(
                canvas(
                    |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_, hit, w, cx| {
                        if hit.is_hovered(w) {
                            let hover = cx.default_global::<Hover>();
                            hover.hit = Some(link.url.clone());
                            hover.hit_link = Some(link.clone());
                        }
                        let hovered = hit.is_hovered(w);
                        w.on_mouse_event(move |_: &MouseMoveEvent, phase, w, _| {
                            if phase.bubble() && (hovered || hit.is_hovered(w)) {
                                w.refresh();
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        Some(base::InlineElement::new(row))
    }
}

struct Display {
    source: SharedString,
    cwd: Option<PathBuf>,
    decorated: SharedString,
    icons: Icons,
    _task: Task<()>,
}

pub(in crate::content) fn decorate(
    body: SharedString,
    cwd: Option<&Path>,
    table: bool,
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> (SharedString, Icons) {
    if !(body.contains("://") || body.contains('[') || body.contains("www.")) {
        return (body, Icons::default());
    }
    let state = window.use_keyed_state(id, cx, |_, _| None::<Display>);
    if state
        .read(cx)
        .as_ref()
        .is_none_or(|d| d.source != body || d.cwd.as_deref() != cwd)
    {
        state.update(cx, |state, cx| {
            let (decorated, icons) = state
                .as_ref()
                .and_then(|previous| {
                    if previous.cwd.as_deref() != cwd || previous.source == previous.decorated {
                        return None;
                    }
                    let suffix = body.strip_prefix(previous.source.as_str())?;
                    Some((
                        SharedString::from(format!("{}{suffix}", previous.decorated)),
                        previous.icons.clone(),
                    ))
                })
                .unwrap_or_else(|| (body.clone(), Icons::default()));
            let input = body.clone();
            let root = cwd.map(Path::to_owned);
            let task = cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { insert_icons(&input, root.as_deref(), table) })
                    .await;
                let _ = this.update(cx, |state, cx| {
                    if let Some(display) = state {
                        let (next, icons) =
                            result.unwrap_or_else(|| (display.source.clone(), Icons::default()));
                        if next != display.decorated {
                            display.decorated = next;
                            display.icons = icons;
                            cx.notify();
                        }
                    }
                });
            });
            *state = Some(Display {
                source: body,
                cwd: cwd.map(Path::to_owned),
                decorated,
                icons,
                _task: task,
            });
        });
    }
    let display = state.read(cx).as_ref().unwrap();
    (display.decorated.clone(), display.icons.clone())
}

// Keep native link marks and click handling. Inline objects are atomic, so
// break labels at word boundaries and bound long unbroken runs.
fn insert_icons(body: &str, cwd: Option<&Path>, table: bool) -> Option<(SharedString, Icons)> {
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
    let mut parts = HashMap::new();
    let mut display = String::new();
    let mut start = 0;
    for node in links {
        let url = match node {
            Node::Link(link) if link.title.as_deref() == Some("attachment") => continue,
            Node::Link(link) => &link.url,
            Node::LinkReference(link) => {
                let Some(url) = definitions.get(&link.identifier) else {
                    continue;
                };
                *url
            }
            _ => unreachable!(),
        };
        let mut icon = *icons.entry(url).or_insert_with(|| match resolve(url, cwd) {
            Some(Target::Web(_)) => Some(Glyph::Globe),
            Some(Target::File(_)) => Some(Glyph::File),
            Some(Target::Folder(_)) => Some(Glyph::Folder),
            None => None,
        });
        let span = node.position()?;
        let source = body.get(span.start.offset..span.end.offset)?;
        let inline = source.starts_with('[') && matches!(node, Node::Link(_));
        let link = Arc::new(Link {
            url: url.clone().into(),
            fade: Mutex::new(Transition::new(0.)),
        });
        display.push_str(body.get(start..span.start.offset)?);
        display.push('[');
        let mut nodes: Vec<_> = node.children()?.iter().rev().collect();
        let mut cursor = span.start.offset + usize::from(source.starts_with('['));
        while let Some(child) = nodes.pop() {
            let pos = child.position()?;
            let label = match child {
                Node::Text(text) => text.value.as_str(),
                Node::InlineCode(code) => code.value.as_str(),
                _ => {
                    if let Some(children) = child.children() {
                        nodes.extend(children.iter().rev());
                    }
                    continue;
                }
            };
            if source.starts_with('[') {
                display.push_str(body.get(cursor..pos.start.offset)?);
            }
            for word in label.split_word_bounds() {
                let mut remaining = word;
                while !remaining.is_empty() {
                    let end = remaining
                        .grapheme_indices(true)
                        .nth(16)
                        .map_or(remaining.len(), |(i, _)| i);
                    let (chunk, rest) = remaining.split_at(end);
                    remaining = rest;
                    parts.insert(
                        display.len(),
                        Part {
                            link: link.clone(),
                            icon: icon.take(),
                            label: chunk.to_owned().into(),
                            code: matches!(child, Node::InlineCode(_)),
                        },
                    );
                    display.push_str("![");
                    display.push_str(
                        &chunk
                            .replace('\\', "\\\\")
                            .replace('[', "\\[")
                            .replace(']', "\\]"),
                    );
                    display.push_str("](e:link)");
                }
            }
            cursor = pos.end.offset;
        }
        if inline {
            display.push_str(body.get(cursor..span.end.offset)?);
            start = span.end.offset;
            continue;
        }
        if source.starts_with('[') {
            let end = node.children()?.last()?.position()?.end.offset;
            display.push_str(body.get(cursor..end)?);
        }
        display.push_str("](<");
        display.push_str(
            &url.replace('&', "&amp;")
                .replace('\\', "\\\\")
                .replace('<', "\\<")
                .replace('>', "\\>"),
        );
        display.push_str(">)");
        start = span.end.offset;
    }
    if parts.is_empty() {
        return None;
    }
    display.push_str(&body[start..]);
    Some((display.into(), Icons(Some(Arc::new(parts)))))
}
