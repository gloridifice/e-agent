//! Stateless settings layout. The host owns search, disclosure state and actions.
use super::{
    action::{self, Variant},
    column,
    form::{description, dialog, dialog_stroke},
    glyph, row,
    surface::Surface,
};
use crate::{Glyph, theme, typography::text};
use yummy_gpui::kit::{
    component::{
        Sizable, Size,
        input::{Input, InputState},
    },
    prelude::FluentBuilder,
    *,
};

mod help;
pub use help::help_row;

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

    pub fn rail(self, name: &'static str) -> Div {
        column()
            .flex_1()
            .min_h_0()
            .gap(HEADER_GAP)
            .when(!self.compact, |rail| rail.child(title(name).pl(px(8.))))
    }

    pub fn surface(
        self,
        progress: f32,
        rail: impl IntoElement,
        body: impl IntoElement,
        cx: &App,
    ) -> Div {
        let c = theme::colors(cx);
        let (rail_bg, panel_bg) = match theme::selected(cx) {
            theme::Preset::Ferra => (c.panel, c.panel),
            theme::Preset::Dark => (c.panel, c.surface),
            theme::Preset::Light => (c.surface, c.panel),
        };
        let radius = px(theme::radius(cx).xl.into());
        let top = px(16.);
        dialog(self.width, self.height, progress, cx)
            .items_start()
            .bg(rgb(panel_bg))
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

pub const INSET: Pixels = px(12.);
pub const HEADER_GAP: Pixels = px(14.);
pub const CONTROL_HEIGHT: Pixels = px(28.);
const ROW_PADDING: Pixels = px(4.);
pub const ROW_HEIGHT: Pixels = px(32.);
pub const ICON_SIZE: f32 = 16.;
const ICON_GAP: Pixels = px(12.);

fn card_fill(cx: &App) -> Rgba {
    let c = theme::colors(cx);
    match theme::selected(cx) {
        theme::Preset::Ferra => rgb(c.surface),
        theme::Preset::Dark => rgb(c.panel),
        theme::Preset::Light => rgb(0xffffff).opacity(0.4),
    }
}

pub fn header(name: &'static str) -> Div {
    row()
        .flex_none()
        .gap(px(10.))
        .child(title(name).flex_1().min_w_0())
}

pub fn header_action(
    w: &mut Window,
    cx: &App,
    id: &'static str,
    icon: Glyph,
    name: &'static str,
    icon_only: bool,
) -> Stateful<Div> {
    super::action::ghost_button(w, cx, id)
        .aria_label(name)
        .child(glyph(icon, ICON_SIZE))
        .when(icon_only, |b| b.tooltip(super::tooltip(name)))
        .when(!icon_only, |b| b.child(name))
}

pub fn page_body(header: Div) -> Div {
    column()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .gap(px(12.))
        .text_size(text(14.))
        .child(header)
}

pub fn section(label: impl Into<SharedString>, cx: &App) -> Div {
    description(label, cx)
        .flex_none()
        .line_height(relative(1.4))
}

pub fn list() -> Div {
    column().flex_none().gap(px(8.)).line_height(relative(1.4))
}

pub fn button(w: &mut Window, cx: &App, id: impl Into<ElementId>) -> Stateful<Div> {
    button_with(w, cx, id, Variant::Default)
}

pub fn button_with(
    w: &mut Window,
    cx: &App,
    id: impl Into<ElementId>,
    variant: Variant,
) -> Stateful<Div> {
    action::button_with(w, cx, id, variant)
        .min_h(CONTROL_HEIGHT)
        .shadow(vec![])
}

pub fn disabled_button(cx: &App, label: impl Into<SharedString>) -> Div {
    action::disabled_button(cx, label)
        .min_h(CONTROL_HEIGHT)
        .shadow(vec![])
}

pub fn input(
    state: &Entity<InputState>,
    cx: &App,
    configure: impl FnOnce(Input) -> Input,
) -> super::input::InputSurface {
    super::input::input(state, cx, |i| configure(i.with_size(Size::Small)))
        .flat()
        .flex()
        .flex_col()
        .justify_center()
        .min_h(CONTROL_HEIGHT)
}

pub fn search_field(
    state: &Entity<InputState>,
    label: &'static str,
    cx: &App,
    configure: impl FnOnce(Input) -> Input,
) -> super::input::InputSurface {
    super::input::search_field(state, label, cx, configure).min_h(CONTROL_HEIGHT)
}

/// Full-row controls extend 8 px beyond their text. Keep the remaining gutter inside the card.
pub fn card(cx: &App) -> Div {
    list()
        .text_size(text(14.))
        .px(INSET)
        .gap(ROW_PADDING)
        .py(ROW_PADDING)
        .rounded(px(theme::radius(cx).lg.into()))
        .bg(card_fill(cx))
}

pub fn label_offset() -> Pixels {
    px(ICON_SIZE) + ICON_GAP
}

pub fn label_inset() -> Pixels {
    INSET + label_offset()
}

pub fn divider(cx: &App) -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .bg(rgb(theme::colors(cx).border).opacity(0.65))
}

pub fn grouped(rows: impl IntoIterator<Item = impl IntoElement>, cx: &App) -> Div {
    grouped_at(rows, label_offset(), cx)
}

pub fn grouped_at(
    rows: impl IntoIterator<Item = impl IntoElement>,
    offset: Pixels,
    cx: &App,
) -> Div {
    let mut group = card(cx);
    for (index, item) in rows.into_iter().enumerate() {
        group = group
            .when(index != 0, |g| g.child(divider(cx).ml(offset)))
            .child(item);
    }
    group
}

/// Keep one scroll target per item in indexed or virtualized lists.
pub fn group_item(first: bool, last: bool, label_start: Pixels, cx: &App) -> Div {
    let radius = px(theme::radius(cx).lg.into());
    column()
        .flex_none()
        .bg(card_fill(cx))
        .pb(ROW_PADDING)
        .gap(ROW_PADDING)
        .when(first, |row| row.pt(ROW_PADDING).rounded_t(radius))
        .when(last, |row| row.rounded_b(radius))
        .when(!first, |row| {
            row.child(divider(cx).ml(label_start).mr(INSET))
        })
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

pub fn setting_icon(icon: Glyph) -> impl IntoElement {
    glyph(icon, ICON_SIZE).opacity(0.7)
}

pub fn label(icon: Glyph, content: impl IntoElement) -> Div {
    leading(setting_icon(icon), content)
}

pub fn caption(
    icon: impl IntoElement,
    title: &'static str,
    help: Option<impl Into<SharedString>>,
    cx: &App,
) -> Div {
    leading(
        icon,
        column()
            .gap(px(2.5))
            .child(title)
            .when_some(help, |d, help| {
                d.min_h(px(47.)).justify_center().child(
                    description(help, cx)
                        .text_size(text(12.))
                        .line_height(relative(1.45)),
                )
            }),
    )
}

pub fn parent_row(
    id: impl Into<ElementId>,
    (icon, title): (Glyph, &'static str),
    help: Option<&'static str>,
    editor: impl IntoElement,
    open: bool,
    stacked: bool,
    cx: &App,
) -> Stateful<Div> {
    let c = theme::colors(cx);
    let color = rgb(if open { c.accent } else { c.text_secondary });
    let copy = caption(glyph(icon, ICON_SIZE).text_color(color), title, help, cx);
    list()
        .interactive_row(cx)
        .py_0()
        .id(id)
        .aria_label(title)
        .cursor_pointer()
        .hover(|s| s.bg(rgb(c.hover)))
        .focus_visible(|s| s.bg(rgb(c.hover)))
        .child(
            row()
                .gap(px(12.))
                .child(property_row(copy, editor, stacked).flex_1())
                .child(
                    glyph(
                        if open {
                            Glyph::ChevronDown
                        } else {
                            Glyph::ChevronRight
                        },
                        14.,
                    )
                    .text_color(color),
                ),
        )
}

pub fn control(control: impl IntoElement, cx: &App) -> Div {
    card(cx).child(control)
}

pub fn property(label: impl IntoElement, editor: impl IntoElement, stacked: bool, cx: &App) -> Div {
    card(cx).child(property_row(label, editor, stacked))
}

pub fn field_row(
    icon: Glyph,
    name: impl IntoElement,
    editor: impl IntoElement,
    stacked: bool,
) -> Div {
    property_row(
        label(icon, name),
        div().w(rems(21.)).max_w_full().child(editor),
        stacked,
    )
}

pub fn property_row(label: impl IntoElement, editor: impl IntoElement, stacked: bool) -> Div {
    row()
        .flex_none()
        .min_w_0()
        .min_h(ROW_HEIGHT)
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
    branch_row(content, false, cx)
}

pub fn branches<const N: usize>(items: [impl IntoElement; N], cx: &App) -> Div {
    list().children(
        items
            .into_iter()
            .enumerate()
            .map(|(i, content)| branch_row(content, i + 1 < N, cx)),
    )
}

fn branch_row(content: impl IntoElement, continued: bool, cx: &App) -> Div {
    let c = theme::colors(cx);
    let line = rgb(c.text).opacity(0.16);
    let center = INSET + px(ICON_SIZE / 2.);
    let bend = px(9.);
    let gap = px(8.);
    let height = gap + ROW_PADDING + ROW_HEIGHT / 2.;
    row()
        .items_start()
        .flex_none()
        .min_w_0()
        .when(continued, |r| {
            r.relative().child(
                div()
                    .absolute()
                    .left(center - px(1.))
                    .top(height - gap - bend)
                    .bottom_0()
                    .w(px(2.))
                    .bg(line),
            )
        })
        .child(
            div()
                .flex_none()
                .ml(center - px(1.))
                .mr(px(4.))
                .mt(-gap)
                .w(label_inset() - center - px(3.))
                .h(height)
                .border_l_2()
                .border_b_2()
                .border_color(line)
                .rounded_bl(bend),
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
