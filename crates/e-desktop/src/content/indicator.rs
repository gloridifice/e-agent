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

pub(super) use e_native_ui::content::activity::compact::marker;
