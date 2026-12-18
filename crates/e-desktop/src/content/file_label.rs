use super::*;

#[derive(PartialEq)]
struct Style {
    font: Font,
    size: Pixels,
    scale: f32,
    verb: Hsla,
    name: Hsla,
}

struct Label {
    style: Style,
    verb: ShapedLine,
    name: ShapedLine,
    separator: Option<ShapedLine>,
}

// Retain only the last shaped label for this visible target. GPUI still lays out
// the target, wraps it with its siblings and measures its actual hit bounds.
pub(super) fn restored(
    index: usize,
    text: (&str, &str),
    colors: (Rgba, Rgba),
    separator: bool,
    available: Pixels,
    w: &mut Window,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let (verb, name) = text;
    if name.is_empty() || name.contains(['\r', '\n', '\t']) {
        return None;
    }
    let ty = crate::typography::current(cx);
    let rem = ty.rem(ty.conversation);
    let style = Style {
        font: mono_font(cx),
        size: mono(cx, 13.).to_pixels(rem),
        scale: w.scale_factor(),
        verb: colors.0.into(),
        name: colors.1.into(),
    };
    let label = w.with_global_id(("file-label", index).into(), |id, w| {
        w.with_element_state(id, |old: Option<Rc<Label>>, w| {
            let label = old
                .filter(|l| {
                    l.style == style
                        && l.verb.text.as_ref() == verb
                        && l.name.text.as_ref() == name
                        && l.separator.is_some() == separator
                })
                .unwrap_or_else(|| {
                    let shape = |text: &str, color| {
                        let run = TextRun {
                            len: text.len(),
                            font: style.font.clone(),
                            color,
                            ..Default::default()
                        };
                        w.text_system()
                            .shape_line(text.to_owned().into(), style.size, &[run], None)
                    };
                    Rc::new(Label {
                        verb: shape(verb, style.verb),
                        name: shape(name, style.name),
                        separator: separator.then(|| shape(";", style.name)),
                        style,
                    })
                });
            (label.clone(), label)
        })
    });
    // Match GPUI's text measurement followed by Taffy's per-leaf device rounding.
    let scale = w.scale_factor();
    let advance = |line: &ShapedLine| (line.width().ceil() * scale).ceil() / scale;
    let name_x = advance(&label.verb) + px(4.);
    let end = name_x + advance(&label.name);
    let width = end + label.separator.as_ref().map_or(px(0.), advance);
    // Leave borderline targets to flex's native ellipsis and device rounding.
    if width + px(2.) > available {
        return None;
    }
    let height = w.pixel_snap(mono(cx, ACTIVITY_HEIGHT).to_pixels(rem));
    Some(
        canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                let mut paint = |line: &ShapedLine, offset| {
                    let origin = point(w.pixel_snap(bounds.left() + offset), bounds.top());
                    let _ = line.paint(origin, height, TextAlign::Left, None, w, cx);
                };
                paint(&label.verb, px(0.));
                paint(&label.name, name_x);
                if let Some(separator) = &label.separator {
                    paint(separator, end);
                }
            },
        )
        .w(width)
        .h(height)
        .flex_none(),
    )
}
