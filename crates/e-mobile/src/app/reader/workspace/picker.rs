use super::*;
use e_native_ui::components::surface::ControlSize;
use std::time::Duration;

mod models;
pub(in crate::app::reader) use models::ModelPicker;

pub(super) fn agent_mark(backend: BackendId, size: f32) -> Svg {
    svg()
        .path(format!("agents/{}.svg", backend.name()))
        .flex_shrink_0()
        .size(px(size))
}

pub(super) fn caret() -> impl IntoElement {
    glyph(Glyph::ChevronUp, 15.)
}

impl Mobile {
    pub(super) fn choose_model(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        dismiss(w, cx);
        self.reader.choosing = Some(ModelPicker::new(
            self.reader.route.as_ref().map(|r| r.backend),
        ));
        cx.notify();
    }

    pub(super) fn create_button(&self, route: &Route, cx: &Context<Self>) -> Div {
        let c = theme::colors(cx);
        row()
            .flex_shrink_0()
            .bg(rgb(c.accent))
            .rounded(ControlSize::Default.radius(cx))
            .overflow_hidden()
            .child(
                touch_button("create", Variant::Primary, cx)
                    .aria_label("New conversation")
                    .flex_1()
                    .min_w(px(44.))
                    .min_h(px(50.))
                    .rounded_r_none()
                    .justify_start()
                    .pl(px(14.))
                    .child(glyph(Glyph::Plus, 19.))
                    .child(div().min_w_0().truncate().child("New conversation"))
                    .on_click(cx.listener(|this, _, w, cx| this.enter(None, w, cx))),
            )
            .child(div().w(px(1.)).h(px(24.)).bg(rgb(c.panel).opacity(0.28)))
            .child(
                touch_button("model", Variant::Primary, cx)
                    .aria_label(format!("Choose a model: {}", model_name(route)))
                    .rounded_l_none()
                    .min_h(px(50.))
                    .max_w(relative(0.46))
                    .px(px(14.))
                    .child(agent_mark(route.backend, 18.).text_color(rgb(c.panel)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(route.model.as_ref().map_or_else(
                                || route.backend.display_name().to_owned(),
                                |model| model.model.clone(),
                            )),
                    )
                    .child(caret())
                    .on_click(cx.listener(|this, _, w, cx| this.choose_model(w, cx))),
            )
    }

    fn sheet_swipe(&mut self, event: &BackGestureEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.phase != BackGesturePhase::Committed {
            return;
        }
        if let Some(picker) = &mut self.reader.choosing
            && picker.nested()
        {
            picker.back();
            cx.notify();
        } else {
            self.workspace_back(w, cx);
        }
    }

    pub(super) fn sheet(
        &self,
        title: &'static str,
        body: impl IntoElement,
        cx: &Context<Self>,
    ) -> Div {
        let c = theme::colors(cx);
        let sheet = column()
            .relative()
            .occlude()
            .on_back_gesture(cx.listener(Self::sheet_swipe))
            .w_full()
            .max_w(px(560.))
            .max_h(relative(0.82))
            .rounded_t(px(20.))
            .bg(rgb(c.panel))
            .child(
                row()
                    .flex_shrink_0()
                    .h(px(56.))
                    .pl(px(16.))
                    .pr(px(6.))
                    .border_b_1()
                    .border_color(rgb(c.surface))
                    .when(
                        self.reader
                            .choosing
                            .as_ref()
                            .is_some_and(ModelPicker::nested),
                        |bar| {
                            bar.pl(px(4.)).child(
                                icon("picker-back", "Back", Glyph::ArrowLeft, cx).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Some(picker) = &mut this.reader.choosing {
                                            picker.back();
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                        },
                    )
                    .child(heading(title).flex_1())
                    .child(
                        icon("close-sheet", "Close", Glyph::Close, cx)
                            .on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
                    ),
            )
            .child(body);
        column()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .justify_end()
            .items_center()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x00000080))
                    .id("sheet-backdrop")
                    .on_back_gesture(cx.listener(Self::sheet_swipe))
                    .on_click(cx.listener(|this, _, w, cx| this.back(w, cx))),
            )
            .child(sheet.with_animation(
                "bottom-sheet",
                Animation::new(Duration::from_millis(190)),
                |sheet, t| sheet.top(relative(0.82 * (1. - t).powi(3))),
            ))
    }
}
