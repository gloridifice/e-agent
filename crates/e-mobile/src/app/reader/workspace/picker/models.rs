use super::*;
use e_runtime::host_catalog::ModelChoice;
use std::collections::HashSet;

#[derive(Default)]
pub(in crate::app::reader) struct ModelPicker {
    agent: Option<BackendId>,
    provider: Option<String>,
    // The host catalog is immutable for the lifetime of the sheet.
    model: Option<usize>,
}

impl ModelPicker {
    pub(super) fn new(agent: Option<BackendId>) -> Self {
        Self {
            agent,
            ..Self::default()
        }
    }

    pub(super) fn nested(&self) -> bool {
        self.provider.is_some()
    }

    pub(super) fn back(&mut self) {
        if self.model.take().is_none() {
            self.provider = None;
        }
    }
}

fn option(index: usize, label: &str, selected: bool, next: bool, cx: &App) -> Stateful<Div> {
    let c = theme::colors(cx);
    touch_button(("choice", index), Variant::Default, cx)
        .aria_label(label.to_owned())
        .aria_selected(selected)
        .px(px(14.))
        .text_size(px(16.))
        .when(selected, |v| {
            v.border_1().border_color(rgb(c.accent).opacity(0.55))
        })
        .min_h(px(50.))
        .py(px(10.))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_color(rgb(c.text))
                .child(label.to_owned()),
        )
        .when(selected, |v| {
            v.child(glyph(Glyph::Check, 18.).text_color(rgb(c.accent)))
        })
        .when(next, |v| v.child(glyph(Glyph::ChevronRight, 16.)))
}

fn list(id: impl Into<ElementId>, context: Div) -> Stateful<Div> {
    column()
        .id(id)
        .flex_1()
        .min_w_0()
        .overflow_y_scroll()
        .p(px(16.))
        .gap(px(8.))
        .child(context.flex_shrink_0())
}

impl Mobile {
    pub(in crate::app::reader::workspace) fn model_sheet(
        &self,
        picker: &ModelPicker,
        w: &mut Window,
        cx: &Context<Self>,
    ) -> Div {
        let Some(models) = self
            .reader
            .models
            .as_ref()
            .filter(|m| !m.choices.is_empty())
        else {
            return self.sheet(
                "Choose a model",
                empty(
                    Glyph::Cpu,
                    "No models available",
                    "This host hasn’t offered a model.",
                    cx,
                ),
                cx,
            );
        };
        let agent = picker.agent.unwrap_or(models.choices[0].route.backend);
        let (title, body) = if let Some(index) = picker.model {
            (
                "Thinking effort",
                self.efforts(&models.choices[index], cx).into_any_element(),
            )
        } else if let Some(provider) = &picker.provider {
            (
                "Models",
                self.provider_models(models, agent, provider, cx)
                    .into_any_element(),
            )
        } else {
            (
                "Providers",
                self.providers(models, agent, cx).into_any_element(),
            )
        };
        let body = if picker.nested() {
            let c = theme::colors(cx);
            row()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(
                    target("picker-back", "Back", cx)
                        .justify_center()
                        .w(px(69.))
                        .rounded_none()
                        .border_r_1()
                        .border_color(rgb(c.surface))
                        .active(move |s| s.text_color(rgb(c.accent)))
                        .child(glyph(Glyph::ArrowLeft, 20.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(picker) = &mut this.reader.choosing {
                                picker.back();
                                cx.notify();
                            }
                        })),
                )
                .child(body)
                .into_any_element()
        } else {
            body
        };
        let depth = f32::from(picker.nested()) + f32::from(picker.model.is_some());
        let shift =
            depth - e_native_ui::components::motion::scalar("picker-step", depth, 190., w, cx);
        self.sheet(
            title,
            column().h(px(372.)).overflow_hidden().child(
                column()
                    .flex_1()
                    .relative()
                    .left(relative(shift * 0.18))
                    .opacity(1. - shift.abs().min(1.))
                    .child(body),
            ),
            cx,
        )
    }

    fn select_route(&mut self, route: Route, cx: &mut Context<Self>) {
        self.reader.route = Some(route);
        self.reader.choosing = None;
        cx.notify();
    }

    fn providers(&self, models: &Models, agent: BackendId, cx: &Context<Self>) -> Div {
        let c = theme::colors(cx);
        let mut rail = column()
            .id("agents")
            .overflow_y_scroll()
            .flex_shrink_0()
            .p(px(10.))
            .gap(px(6.))
            .border_r_1()
            .border_color(rgb(c.surface));
        let mut agents = HashSet::new();
        let mut providers = HashSet::new();
        let mut choices = list(agent.name(), caption(agent.display_name().to_owned(), cx));
        let current = self.reader.route.as_ref().filter(|r| r.backend == agent);
        let mut default = None;
        for (i, choice) in models.choices.iter().enumerate() {
            let backend = choice.route.backend;
            if agents.insert(backend) {
                let active = agent == backend;
                rail = rail.child(
                    target(("agent", i), backend.display_name(), cx)
                        .justify_center()
                        .size(px(48.))
                        .aria_selected(active)
                        .active(move |s| s.text_color(rgb(c.accent)))
                        .child(agent_mark(backend, 24.).text_color(rgb(if active {
                            c.accent
                        } else {
                            c.text_secondary
                        })))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reader.choosing = Some(ModelPicker::new(Some(backend)));
                            cx.notify();
                        })),
                );
            }
            if backend != agent {
                continue;
            }
            let Some(model) = &choice.route.model else {
                default = Some((i, choice.route.clone()));
                continue;
            };
            if providers.insert(&model.provider) {
                let provider = model.provider.clone();
                let selected = current
                    .and_then(|r| r.model.as_ref())
                    .is_some_and(|m| m.provider == provider);
                choices = choices.child(option(i, &provider, selected, true, cx).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(picker) = &mut this.reader.choosing {
                            picker.provider = Some(provider.clone());
                            cx.notify();
                        }
                    }),
                ));
            }
        }
        if let Some((i, route)) = default {
            choices = choices.child(
                option(i, "Agent default", current == Some(&route), false, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.select_route(route.clone(), cx)),
                ),
            );
        }
        row()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(rail)
            .child(choices)
    }

    fn provider_models(
        &self,
        models: &Models,
        agent: BackendId,
        provider: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let mut choices = list(
            "provider-models",
            caption(format!("{} · {provider}", agent.display_name()), cx),
        );
        for (i, choice) in models.choices.iter().enumerate() {
            let Some(model) = &choice.route.model else {
                continue;
            };
            if choice.route.backend != agent || model.provider != provider {
                continue;
            }
            let selected = self
                .reader
                .route
                .as_ref()
                .is_some_and(|r| same_model(r, &choice.route));
            let next = !choice.efforts.is_empty();
            let route = choice.route.clone();
            choices = choices.child(
                option(i, &model.model, selected, next, cx)
                    .font_family(CONDENSED)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !next {
                            this.select_route(route.clone(), cx);
                        } else if let Some(picker) = &mut this.reader.choosing {
                            picker.model = Some(i);
                            cx.notify();
                        }
                    })),
            );
        }
        choices
    }

    fn efforts(&self, choice: &ModelChoice, cx: &Context<Self>) -> Stateful<Div> {
        let model = choice.route.model.as_ref().unwrap();
        let mut choices = list(
            "efforts",
            caption(format!("{} / {}", model.provider, model.model), cx).font_family(CONDENSED),
        );
        let mut seen = HashSet::new();
        let default = model.reasoning_effort.as_deref();
        for (i, effort) in std::iter::once(default)
            .chain(choice.efforts.iter().map(|e| Some(e.as_str())))
            .enumerate()
        {
            if !seen.insert(effort) {
                continue;
            }
            let mut route = choice.route.clone();
            route.model.as_mut().unwrap().reasoning_effort = effort.map(str::to_owned);
            let label = match effort {
                None => "Default".into(),
                Some(e) if effort == default => {
                    format!("{} · Default", effort_label(route.backend, e))
                }
                Some(e) => effort_label(route.backend, e).to_owned(),
            };
            let selected = self.reader.route.as_ref() == Some(&route);
            choices =
                choices.child(option(i, &label, selected, false, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.select_route(route.clone(), cx)),
                ));
        }
        choices
    }
}
