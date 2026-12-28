use crate::{theme, typography::text};
use yummy_gpui::kit::{
    App, BoxShadow, ElementId, IntoElement, Pixels, Rems, Rgba, Styled, px, rgb,
};
use yummy_gpui::{CollapsiblePanel, Panel};

#[derive(Clone, Copy, Default)]
pub enum ControlSize {
    Compact,
    #[default]
    Default,
    Large,
}

impl ControlSize {
    pub fn radius(self, cx: &App) -> Pixels {
        let r = theme::radius(cx);
        let [sm, md, lg] = [r.sm, r.md, r.lg].map(f32::from);
        px(match self {
            Self::Compact => sm,
            Self::Default => (sm + 2. * md) / 3.,
            Self::Large => (md + lg) / 2.,
        })
    }

    pub fn height(self) -> Rems {
        text(match self {
            Self::Compact => 26.,
            Self::Default => 32.,
            Self::Large => 38.,
        })
    }

    pub fn apply<T: Styled>(self, element: T, cx: &App) -> T {
        let (padding, font) = match self {
            Self::Compact => (8., 12.),
            Self::Default => (10., 13.),
            Self::Large => (12., 14.),
        };
        element
            .min_h(self.height())
            .px(px(padding))
            .rounded(self.radius(cx))
            .text_size(text(font))
            .line_height(yummy_gpui::kit::relative(1.22))
    }
}

pub(super) const FIELD_INSET: Pixels = px(8.);

pub(super) fn field_text<T: Styled>(element: T) -> T {
    element
        .text_size(text(13.))
        .line_height(yummy_gpui::kit::relative(1.22))
}

pub fn control_fill(cx: &App, hover: f32) -> Rgba {
    let c = theme::colors(cx);
    super::motion::mix(c.panel, c.text, 0.12 + hover * 0.05)
}

fn panel_surface<T: Styled>(frame: T, cx: &App) -> T {
    let colors = theme::colors(cx);
    frame
        .min_w_0()
        .bg(rgb(colors.surface))
        .text_color(rgb(colors.text))
        .rounded(px(theme::radius(cx).lg.into()))
        .border_0()
        .inset_stroke(cx)
}

pub fn panel(cx: &App) -> Panel {
    panel_surface(Panel::new(), cx)
}

pub fn collapsible_panel(
    id: impl Into<ElementId>,
    title: impl IntoElement,
    cx: &App,
) -> CollapsiblePanel {
    panel_surface(CollapsiblePanel::new(id).title(title), cx)
}

pub(super) const INSET_STROKE: Pixels = px(2.);

pub(super) fn inset(ink: Rgba) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), ink.into())
        .spread_radius(INSET_STROKE)
        .inset()
}

pub trait Surface: Styled + Sized {
    /// Extend the hit area without shifting content. Apply to auto-width rows
    /// and their scrolling viewport so its clip includes the same gutter.
    fn row_gutter(self) -> Self {
        let gutter = px(8.);
        self.mx(-gutter).px(gutter)
    }

    fn interactive_row(self, cx: &App) -> Self {
        self.row_gutter()
            .py(px(4.))
            .rounded(ControlSize::Default.radius(cx))
    }

    fn inset_stroke(mut self, cx: &App) -> Self {
        let ink = rgb(theme::colors(cx).text).opacity(0.04);
        self.style()
            .box_shadow
            .get_or_insert_default()
            .push(inset(ink));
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

    fn aside_bubble(self, reply: bool, cx: &App) -> Self {
        let c = theme::colors(cx);
        let r = theme::radius(cx);
        let mut surface = self
            .rounded(px(r.xxl.into()))
            .bg(
                rgb(c.message_user).blend(rgb(0).opacity(if theme::is_light(cx) {
                    0.08
                } else {
                    0.23
                })),
            )
            .inset_stroke(cx)
            .text_color(rgb(c.message_user_text));
        if reply {
            surface = surface.rounded_bl(px(r.md.into()));
        } else {
            surface = surface.rounded_br(px(r.md.into()));
        }
        surface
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
