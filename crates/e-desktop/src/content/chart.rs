mod model;

use super::*;
use model::Kind;
pub(super) use model::{Chart, parse};
use yummy_gpui::kit::component::chart::{AreaChart, BarChart, LineChart, PieChart};

impl Chart {
    pub(super) fn view(&self, cx: &App) -> Div {
        let c = crate::theme::colors(cx);
        let r = crate::theme::radius(cx);
        let accent = rgb(c.accent);
        let data = self.points.iter().cloned();
        let plot = match self.kind {
            Kind::Bar => BarChart::new(data)
                .band(|p| p.label.clone())
                .value(|p| p.value)
                .fill(move |_, _, _, _| accent)
                .value_axis(true)
                .band_tick_count(6)
                .grid(true)
                .interactive(true)
                .appear(false)
                .into_any_element(),
            Kind::Line => LineChart::new(data)
                .x(|p| p.label.clone())
                .y(|p| p.value)
                .linear()
                .stroke(accent)
                .y_axis(true)
                .x_tick_count(6)
                .grid(true)
                .interactive(true)
                .appear(false)
                .into_any_element(),
            Kind::Area => AreaChart::new(data)
                .x(|p| p.label.clone())
                .y(|p| p.value)
                .linear()
                .stroke(accent)
                .fill(accent.opacity(0.24))
                .y_axis(true)
                .x_tick_count(6)
                .grid(true)
                .interactive(true)
                .appear(false)
                .into_any_element(),
            Kind::Pie => {
                let palette = [c.accent, c.success, c.warning, c.error, c.text_secondary];
                PieChart::new(data)
                    .value(|p| p.value as f32)
                    .label(|p| p.label.clone())
                    .color(move |p| {
                        let mut color: Hsla = rgb(palette[p.index % palette.len()]).into();
                        color.h = (color.h + (p.index / palette.len()) as f32 * 0.137).fract();
                        color
                    })
                    .label_color(rgb(c.text).into())
                    .label_line_color(move |_| rgb(c.text_secondary).into())
                    .interactive(true)
                    .appear(false)
                    .into_any_element()
            }
        };
        let [x, y] = self.axes.clone();
        v_flex()
            .w_full()
            .min_w_0()
            .p(px(12.))
            .rounded(px(r.md.into()))
            .bg(rgb(c.panel))
            .text_color(rgb(c.text_secondary))
            .text_size(super::type_size(12.))
            .child(
                div()
                    .w_full()
                    .pr(px(32.))
                    .truncate()
                    .text_color(rgb(c.text))
                    .child(self.title.clone().unwrap_or_default()),
            )
            .when_some(y, |d, t| d.child(div().truncate().child(t)))
            .child(div().w_full().h(px(248.)).child(plot))
            .when_some(x, |d, t| d.child(div().text_center().truncate().child(t)))
    }
}
