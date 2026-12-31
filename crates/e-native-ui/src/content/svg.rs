mod raster;
mod static_svg;

use super::{
    graphics::Graphic,
    rich::{BlockView, Host},
    *,
};
use crate::theme;
use markdown::mdast::Code;
pub(super) use raster::mermaid;

pub(super) const MAX_BYTES: usize = 64 * 1024;
pub(super) struct Graph;

pub(super) fn is_graph(code: &Code, raw: &str) -> bool {
    code.lang.as_deref() == Some("svg")
        && code.meta.as_deref().map(str::trim) == Some("graph")
        && code.value.len() <= MAX_BYTES
        && fence::closed(raw)
}

pub(super) fn raster(source: &str, scale: f32, colors: theme::Colors) -> Option<Arc<RenderImage>> {
    let svg = static_svg::resolve(source, &colors.svg_roles())?;
    raster::render(&svg, scale)
}

#[derive(Default)]
struct State {
    source: SharedString,
    show_code: bool,
    expanded: bool,
}

pub(super) fn view(
    host: &impl Host,
    offset: usize,
    body: &str,
    w: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let state = w.use_keyed_state(("svg-state", offset), cx, |_, _| State::default());
    if state.read(cx).source.as_str() != body {
        state.update(cx, |s, _| {
            *s = State {
                source: body.to_owned().into(),
                ..Default::default()
            }
        });
    }
    let State {
        source,
        show_code,
        expanded,
    } = state.read(cx);
    let source = source.clone();
    let (show_code, expanded) = (*show_code, *expanded);
    let image = Graphic::Svg(source.clone(), theme::selected(cx)).image(w, cx);
    let code = |embedded, w: &mut Window, cx: &mut App| {
        let code = fence::fence(("fence", offset).into(), "svg", body, embedded, w, cx);
        host.block_view(offset, BlockView::Code(code.clone()), cx);
        code.into_any_element()
    };
    let image = match image {
        Some(Some(image)) => image,
        Some(None) => return code(false, w, cx),
        None if show_code => return code(false, w, cx),
        None => return div().w_full().h(px(42.)).into_any_element(),
    };
    let labels = cx.global::<Labels>();
    let copy = labels.copy_svg;
    let (icon, label) = if show_code {
        (Glyph::Image, labels.show_graph)
    } else {
        (Glyph::Code, labels.show_source)
    };
    let content = if show_code {
        code(true, w, cx)
    } else {
        let size = image.size(0);
        let ratio = size.width.0 as f32 / size.height.0 as f32;
        let host = host.clone();
        let zoom = state.clone();
        let picture = div()
            .id("svg-picture")
            .w_full()
            .min_w_0()
            .cursor_pointer()
            .when(expanded, |v| v.overflow_x_scroll())
            .child(
                div()
                    .relative()
                    .w(relative(if expanded { 2. } else { 1. }))
                    .aspect_ratio(ratio)
                    .child(
                        img(image.clone())
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                if !host.open_svg(image.clone(), w, cx) {
                    zoom.update(cx, |s, _| s.expanded = !s.expanded);
                    w.refresh();
                }
            });
        div()
            .w_full()
            .min_w_0()
            .pt(px(32.))
            .child(picture)
            .into_any_element()
    };
    controls::block_actions(
        ("svg-graph", offset),
        Glyph::Image,
        copy,
        source,
        content,
        Some(controls::BlockToggle {
            icon,
            label,
            click: Box::new(move |w, cx| {
                state.update(cx, |s, _| s.show_code = !s.show_code);
                w.refresh();
            }),
        }),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use markdown::{ParseOptions, mdast::Node, to_mdast};

    #[test]
    fn only_explicit_closed_graphs_replace_code() {
        let accepted = |raw: &str| {
            let Node::Root(doc) = to_mdast(raw, &ParseOptions::gfm()).unwrap() else {
                unreachable!()
            };
            let Node::Code(code) = &doc.children[0] else {
                unreachable!()
            };
            super::is_graph(code, raw)
        };
        assert!(accepted("```svg graph\n<svg/>\n```"));
        assert!(accepted("~~~svg graph\n<svg/>\n~~~~"));
        assert!(!accepted("```svg\n<svg/>\n```"));
        assert!(!accepted("```svg graph example\n<svg/>\n```"));
        assert!(!accepted("````svg graph\n<svg/>\n```"));
        assert!(!accepted("```svg graph\n<svg/>"));
    }
}
