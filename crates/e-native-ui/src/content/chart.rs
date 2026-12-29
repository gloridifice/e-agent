mod bars;
mod model;

use super::*;
use model::Kind;
pub(super) use model::{Chart, parse};
use yummy_gpui::kit::component::{
    chart::{AreaChart, PieChart},
    plot::{
        Curve, axis_gutter,
        label::TEXT_SIZE,
        scale::{Scale, ScaleLinear},
        shape::Line,
    },
};

impl Chart {
    fn line_plot(&self, chart: AreaChart<model::Point, SharedString, f64>, accent: Hsla) -> Div {
        let values: Vec<_> = self.points.iter().map(|p| p.value).collect();
        let low = values.iter().copied().fold(0., f64::min);
        let mut high = values.iter().copied().fold(0., f64::max);
        if low == high {
            high = 1.;
        }
        let gutter = px(axis_gutter(px(TEXT_SIZE)));
        let labels = v_flex()
            .flex_none()
            .min_w(px(32.))
            .pr(px(4.))
            .h_full()
            .pb(gutter)
            .justify_between()
            .items_end()
            .text_size(px(TEXT_SIZE))
            .line_height(px(TEXT_SIZE))
            .children((0..=4).map(|i| {
                let tick = high - (high - low) * i as f64 / 4.;
                let label = if tick.abs() < (high - low) * 0.001 {
                    "0".to_owned()
                } else if !(0.1..1_000_000.).contains(&tick.abs()) {
                    format!("{tick:.2e}")
                } else {
                    format!("{tick:.2}")
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                        .to_owned()
                };
                div().child(label)
            }));

        // AreaChart fixes the outline at 1 px. Keep the labels outside both layers
        // so the wider stroke and the native fill/hover share the same plot bounds.
        let stroke = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let step = bounds.size.width.as_f32() / (values.len() - 1) as f32;
                let width = (step / 10.).min(2.5);
                if width <= 1. {
                    return;
                }
                let y = ScaleLinear::new([low, high], [bounds.size.height.as_f32(), 0.]);
                Line::new()
                    .data(values.into_iter().enumerate())
                    .x(move |(i, _)| Some(step * *i as f32))
                    .y(move |(_, value)| y.tick(value))
                    .curve(Curve::Linear)
                    .stroke(accent)
                    .stroke_width(width)
                    .paint(&bounds, window);
            },
        )
        .absolute()
        .inset_0()
        .bottom(gutter);
        let chart = chart
            .y_domain(low, high)
            .y_padding(0., 0.)
            .fill(linear_gradient(
                180.,
                linear_color_stop(accent.opacity(0.18), 0.),
                linear_color_stop(accent.opacity(0.), 1.),
            ));
        h_flex().size_full().child(labels).child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(stroke)
                .child(chart),
        )
    }

    pub(super) fn view(&self, cx: &App) -> Div {
        let c = crate::theme::colors(cx);
        let r = crate::theme::radius(cx);
        let accent: Hsla = rgb(c.accent).into();
        let data = self.points.iter().cloned();
        let plot = match self.kind {
            Kind::Bar => bars::Bars::new(data, accent, rgb(c.text).into()).into_any_element(),
            Kind::Line | Kind::Area => {
                let chart = AreaChart::new(data)
                    .x(|p| p.label.clone())
                    .y(|p| p.value)
                    .linear()
                    .stroke(accent)
                    .x_tick_count(6)
                    // A dashed grid submits a separate quad for every dash on every scroll frame.
                    .grid_dashed(false)
                    .interactive(true)
                    .appear(false);
                if matches!(self.kind, Kind::Line) {
                    self.line_plot(chart, accent).into_any_element()
                } else {
                    chart
                        .y_axis(true)
                        .fill(accent.opacity(0.24))
                        .into_any_element()
                }
            }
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
