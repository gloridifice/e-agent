//! Stateless settings layout. The host owns search, disclosure state and actions.
use super::{
    column,
    form::{dialog, dialog_stroke},
    row,
};
use crate::{theme, typography::text};
use yummy_gpui::kit::{prelude::FluentBuilder, *};

#[derive(Clone, Copy)]
pub struct SettingsPage {
    pub compact: bool,
    pub body_width: Pixels,
    width: Pixels,
    height: Pixels,
    rail_width: Pixels,
    inset: Pixels,
}

impl SettingsPage {
    pub fn new(width: Pixels, height: Pixels, rail_width: Pixels, compact: bool) -> Self {
        let inset = px(if compact { 14. } else { 24. });
        Self {
            width,
            height,
            compact,
            body_width: width - rail_width - inset * 2.,
            rail_width,
            inset,
        }
    }

    pub fn surface(
        self,
        progress: f32,
        rail: impl IntoElement,
        body: impl IntoElement,
        cx: &App,
    ) -> Div {
        let c = theme::colors(cx);
        let rail_bg = if theme::is_light(cx) {
            c.surface
        } else {
            c.background
        };
        let radius = px(theme::radius(cx).xl.into());
        let top = px(16.);
        dialog(self.width, self.height, progress, cx)
            .items_start()
            .bg(rgb(c.panel))
            .child(
                column()
                    .flex_none()
                    .w(self.rail_width)
                    .h_full()
                    .pt(top)
                    .pb(px(12.))
                    .px(px(if self.compact { 8. } else { 12. }))
                    .rounded_l(radius)
                    .bg(rgb(rail_bg))
                    .child(rail),
            )
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pt(top)
                    .pb(px(12.))
                    .px(self.inset)
                    .child(body),
            )
            .child(dialog_stroke(cx))
    }
}

const INSET: Pixels = px(16.);
pub const ICON_SIZE: f32 = 18.;
const ICON_GAP: Pixels = px(16.);
pub const BRANCH_INSET: Pixels = px(44.);

pub fn card_fill(cx: &App) -> Rgba {
    if theme::is_light(cx) {
        rgb(0xffffff).opacity(0.4)
    } else {
        rgb(theme::colors(cx).text).opacity(0.06)
    }
}

pub fn list() -> Div {
    column().flex_none().gap(px(8.)).line_height(relative(1.4))
}

/// Full-row controls extend 8 px beyond their text. Keep the remaining gutter inside the card.
pub fn card(cx: &App) -> Div {
    list()
        .px(INSET)
        .py(px(8.))
        .rounded(px(theme::radius(cx).md.into()))
        .bg(card_fill(cx))
}

pub fn leading(icon: impl IntoElement, copy: impl IntoElement) -> Div {
    row()
        .min_w_0()
        .gap(ICON_GAP)
        .child(
            row()
                .size(px(ICON_SIZE))
                .flex_none()
                .justify_center()
                .child(icon),
        )
        .child(div().min_w_0().flex_1().child(copy))
}

pub fn control(control: impl IntoElement, cx: &App) -> Div {
    card(cx).child(control)
}

pub fn property(label: impl IntoElement, editor: impl IntoElement, stacked: bool, cx: &App) -> Div {
    card(cx).child(property_row(label, editor, stacked))
}

pub fn property_row(label: impl IntoElement, editor: impl IntoElement, stacked: bool) -> Div {
    row()
        .flex_none()
        .min_w_0()
        .min_h(px(36.))
        .py(px(2.))
        .gap(px(if stacked { 6. } else { 12. }))
        .when(stacked, |r| r.flex_col().items_start())
        .child(
            div()
                .min_w_0()
                .when(stacked, |d| d.w_full())
                .when(!stacked, |d| d.flex_1())
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .max_w_full()
                .when(stacked, |d| d.w_full())
                .child(editor),
        )
}

pub fn branch(content: impl IntoElement, cx: &App) -> Div {
    let c = theme::colors(cx);
    let line = rgb(c.text).opacity(0.16);
    let center = INSET + px(ICON_SIZE / 2.);
    row()
        .items_start()
        .flex_none()
        .min_w_0()
        .child(
            div()
                .flex_none()
                .ml(center - px(1.))
                .mr(px(4.))
                .mt(px(-8.))
                .w(BRANCH_INSET - center - px(3.))
                .h(px(34.))
                .border_l_2()
                .border_b_2()
                .border_color(line)
                .rounded_bl(px(9.)),
        )
        .child(column().flex_1().min_w_0().gap(px(10.)).child(content))
}

pub fn title(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(text(20.))
        .line_height(relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}
