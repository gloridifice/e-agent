use crate::theme;
use yummy_gpui::kit::{App, BoxShadow, Styled, px, rgb};

pub trait Surface: Styled + Sized {
    fn inset_stroke(mut self, cx: &App) -> Self {
        let ink = rgb(theme::colors(cx).text).opacity(0.04);
        self.style().box_shadow.get_or_insert_default().push(
            BoxShadow::new(px(0.), px(0.), ink.into())
                .spread_radius(px(2.))
                .inset(),
        );
        self
    }

    fn dock(self, cx: &App) -> Self {
        self.rounded(px(theme::radius(cx).xl.into()))
            .bg(rgb(theme::colors(cx).panel))
            .inset_stroke(cx)
    }

    fn raised(self, cx: &App) -> Self {
        self.rounded(px(theme::radius(cx).lg.into()))
            .bg(rgb(theme::colors(cx).surface))
            .inset_stroke(cx)
    }

    fn composer(self, cx: &App) -> Self {
        self.rounded(px(theme::radius(cx).xxl.into()))
            .bg(rgb(theme::colors(cx).surface))
            .inset_stroke(cx)
    }

    fn bubble(self, cx: &App) -> Self {
        let colors = theme::colors(cx);
        let radius = theme::radius(cx);
        self.rounded(px(radius.xxl.into()))
            .rounded_br(px(radius.md.into()))
            .bg(rgb(colors.message_user))
            .inset_stroke(cx)
            .text_color(rgb(colors.message_user_text))
    }
}

impl<T: Styled> Surface for T {}
