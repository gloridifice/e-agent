use super::*;
use std::{cell::Cell, rc::Rc};
use yummy_gpui::kit::component::{
    chart::BarChart,
    plot::{Plot, PlotElement, PlotHover, TooltipState},
};

fn bar_color(accent: Hsla, index: usize) -> Hsla {
    if index == 0 {
        return accent;
    }
    // Step by the golden angle so adjacent bars stay distinct at any series length.
    Hsla {
        h: (accent.h + index as f32 * 0.381_966).fract(),
        s: accent.s.clamp(0.5, 0.72),
        l: accent.l.clamp(0.35, 0.8),
        ..accent
    }
}

pub(super) struct Bars {
    chart: BarChart<model::Point, SharedString, f64>,
    highlight: Rc<Cell<Option<(usize, f32)>>>,
}

impl Bars {
    pub(super) fn new(data: impl Iterator<Item = model::Point>, accent: Hsla, ink: Hsla) -> Self {
        let highlight = Rc::new(Cell::new(None));
        let active = highlight.clone();
        let chart = BarChart::new(data)
            .band(|p| p.label.clone())
            .value(|p| p.value)
            .fill(move |p, _, _, _| {
                let color = bar_color(accent, p.index);
                match active.get() {
                    Some((index, progress)) if index == p.index => {
                        color.blend(ink.opacity(0.32 * progress))
                    }
                    _ => color,
                }
            })
            .max_band_width(px(56.))
            .value_axis(true)
            .band_tick_count(6)
            .grid_dashed(false)
            .appear(false);
        Self { chart, highlight }
    }
}

impl IntoElement for Bars {
    type Element = PlotElement<Self>;

    fn into_element(self) -> Self::Element {
        PlotElement::new(self)
    }
}

impl Plot for Bars {
    fn id(&self) -> Option<ElementId> {
        Plot::id(&self.chart)
    }

    fn prepaint(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        self.chart.prepaint(bounds, window, cx)
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        self.chart.paint(bounds, window, cx);
    }

    fn hover(&mut self, hover: Option<&PlotHover>, _: &mut Window, _: &mut App) {
        // BarChart::hover dims every other bar. Only pass focus to the selected fill.
        self.highlight
            .set(hover.map(|h| (h.state().index, h.progress())));
    }

    fn tooltip_state(
        &self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &App,
    ) -> Option<TooltipState> {
        self.chart.tooltip_state(position, bounds, cx)
    }

    fn tooltip(
        &self,
        state: &TooltipState,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.chart.tooltip(state, cursor, bounds, window, cx)
    }
}
