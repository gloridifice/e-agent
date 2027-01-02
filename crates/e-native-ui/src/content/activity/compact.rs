use super::*;

#[derive(Default)]
pub struct HeaderVisual<'a> {
    pub working: Option<(&'a AnimationClock, Rgba)>,
    pub open: bool,
    pub selected: bool,
    pub hover: f32,
    pub angle: f32,
}

pub struct Header {
    pub marker: Div,
    pub label: String,
    pub hint: String,
    pub prose: bool,
    pub running: Option<String>,
    pub elapsed: Option<String>,
}

pub fn detail_size(cx: &App) -> Rems {
    mono(cx, 12.)
}
pub fn time_size(cx: &App) -> Rems {
    mono(cx, 11.)
}

pub fn marker(icon: impl IntoElement, badge: Option<(Div, Rgba)>) -> Div {
    h_flex()
        .justify_center()
        .relative()
        .flex_none()
        .size(px(14.))
        .child(icon)
        .when_some(badge, |icon, (badge, background)| {
            icon.child(
                badge
                    .absolute()
                    .right(px(-3.))
                    .bottom(px(-3.))
                    .size(px(10.))
                    .rounded_full()
                    .bg(background),
            )
        })
}

pub fn header_line(summary: Header, visual: HeaderVisual<'_>, cx: &App) -> Div {
    let HeaderVisual {
        working,
        open,
        selected,
        hover,
        angle,
    } = visual;
    let colors = crate::theme::colors(cx);
    let busy = working.is_some();
    let ink = |base, bright| rgb(base).blend(rgb(bright).opacity(hover));
    let sweep = working.map(|(clock, _)| Sweep::new(true, clock, cx));
    let text = |label: String| match &sweep {
        Some(sweep) => sweep.text(label),
        None => StyledText::new(label).into_any_element(),
    };
    let emphasis = if busy || selected || open {
        colors.text_secondary
    } else {
        colors.activity_detail
    };
    let hint_color = if busy || selected {
        colors.message_secondary
    } else {
        colors.activity
    };
    h_flex()
        .w_full()
        .min_w_0()
        .h(mono(cx, 24.))
        .px(px(ACTIVITY_PADDING))
        .text_size(type_size(13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT))
        .text_color(ink(emphasis, colors.message))
        .child(summary.marker)
        .child(
            h_flex()
                .min_w_0()
                .flex_1()
                .gap(px(7.))
                .child(
                    div()
                        .max_w(relative(0.68))
                        .flex_none()
                        .truncate()
                        .child(text(summary.label)),
                )
                .when(!summary.hint.is_empty() && !(open && busy), |el| {
                    el.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(ink(hint_color, colors.message_secondary))
                            .when(!summary.prose, |hint| {
                                hint.font(mono_font(cx)).text_size(detail_size(cx))
                            })
                            .child(text(summary.hint)),
                    )
                })
                .child(
                    div().flex_none().opacity(0.8 * hover.max(angle)).child(
                        glyph(Glyph::ChevronRight, 13.)
                            .rotate(Radians(std::f32::consts::FRAC_PI_2 * angle)),
                    ),
                ),
        )
        .when_some(summary.running.filter(|_| !open), |el, label| {
            el.child(div().flex_none().text_size(type_size(12.)).child(label))
        })
        .when_some(summary.elapsed, |el, label| {
            el.child(
                elapsed(label, cx)
                    .font(mono_font(cx))
                    .text_size(time_size(cx))
                    .text_color(if busy || selected {
                        rgb(colors.message_secondary)
                    } else {
                        ink(colors.activity_detail, colors.message_secondary)
                    }),
            )
        })
}

// Each virtual row paints its own section of the connector.
pub fn connect(stack: Div, detail: bool, previous: bool, next: bool, cx: &App) -> Div {
    let ty = crate::typography::current(cx);
    connect_at_rem(stack, detail, previous, next, ty.rem(ty.conversation), cx)
}

pub fn connect_at_rem(
    stack: Div,
    detail: bool,
    previous: bool,
    next: bool,
    rem: Pixels,
    cx: &App,
) -> Div {
    let rule = || {
        div()
            .absolute()
            .left(px(ACTIVITY_PADDING) + mono(cx, 7.).to_pixels(rem))
            .w(px(1.))
            .bg(rgb(crate::theme::colors(cx).border))
    };
    stack
        .relative()
        .when(!detail && previous, |el| {
            el.child(rule().top_0().h(mono(cx, 4.)))
        })
        .when(detail || next, |el| {
            el.child(
                rule()
                    .top(if detail { mono(cx, 0.) } else { mono(cx, 20.) })
                    .bottom_0(),
            )
        })
}
