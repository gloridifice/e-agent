use super::*;

pub(super) trait MessageIndicator {
    fn render(&self, clock: &AnimationClock, cx: &App) -> AnyElement;
}

pub(super) struct Symbol(pub &'static str);

impl MessageIndicator for Symbol {
    fn render(&self, _: &AnimationClock, _: &App) -> AnyElement {
        div().text_center().child(self.0).into_any_element()
    }
}

pub(super) fn marker(icon: Icon, badge: Option<(Div, Rgba)>) -> Div {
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
