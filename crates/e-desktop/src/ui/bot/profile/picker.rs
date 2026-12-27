use super::*;
use crate::port::same_model;
use e_runtime::bot::valid_route_part;
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone, PartialEq)]
enum Effort {
    Bot,
    Native,
    Fixed(String),
}

impl Effort {
    fn label(&self) -> &str {
        match self {
            Self::Bot => tr("Bot 决定", "Bot decides"),
            Self::Native => tr("模型默认", "Model default"),
            Self::Fixed(id) => id,
        }
    }
}

struct Model {
    route: Route,
    name: String,
    options: Vec<Effort>,
}

struct Group {
    backend: BackendId,
    provider: String,
    models: Rc<Vec<Model>>,
}

#[derive(Default)]
pub(super) struct Picker {
    replace: Option<usize>,
    groups: Vec<Group>,
    group: usize,
    in_models: bool,
    filtered: Rc<Vec<usize>>,
    model: usize,
    effort: usize,
    providers: ScrollHandle,
    models: UniformListScrollHandle,
}

pub(super) fn available(catalog: &[(Route, Vec<String>)], route: &Route, dynamic: bool) -> bool {
    let Some((_, levels)) = catalog.iter().find(|(r, _)| same_model(route, r)) else {
        return false;
    };
    let Some(model) = &route.model else {
        return false;
    };
    if dynamic {
        levels.iter().any(|e| valid_route_part(e))
    } else {
        model
            .reasoning_effort
            .as_ref()
            .is_none_or(|e| levels.contains(e))
    }
}

impl Picker {
    fn new(
        catalog: &[(Route, Vec<String>)],
        replace: Option<usize>,
        original: Option<&RouteDraft>,
    ) -> Self {
        let mut groups = Vec::new();
        for backend in [BackendId::Pi, BackendId::Codex] {
            let mut by_provider = BTreeMap::<String, Vec<Model>>::new();
            for (route, levels) in catalog.iter().filter(|(r, _)| r.backend == backend) {
                let mut route = route.clone();
                let Some(m) = &mut route.model else { continue };
                if !valid_route_part(&m.provider) || !valid_route_part(&m.model) {
                    continue;
                }
                m.reasoning_effort = None;
                let mut options = vec![Effort::Native];
                for e in levels.iter().filter(|e| valid_route_part(e)) {
                    let fixed = Effort::Fixed(e.clone());
                    if !options.contains(&fixed) {
                        options.push(fixed);
                    }
                }
                if options.len() > 1 {
                    options.insert(0, Effort::Bot);
                }
                by_provider
                    .entry(m.provider.clone())
                    .or_default()
                    .push(Model {
                        name: m.model.clone(),
                        route,
                        options,
                    });
            }
            for (provider, mut models) in by_provider {
                models.sort_by(|a, b| a.name.cmp(&b.name));
                groups.push(Group {
                    backend,
                    provider,
                    models: Rc::new(models),
                });
            }
        }
        let mut picker = Self {
            groups,
            replace,
            ..Default::default()
        };
        if let Some(draft) = original
            && let Some(model) = &draft.route.model
        {
            picker.group = picker
                .groups
                .iter()
                .position(|g| g.backend == draft.route.backend && g.provider == model.provider)
                .unwrap_or(0);
            picker.providers.scroll_to_item(picker.group);
        }
        picker
    }

    fn selected(&self) -> Option<&Model> {
        self.groups
            .get(self.group)?
            .models
            .get(*self.filtered.get(self.model)?)
    }

    fn select(&mut self, index: usize) {
        self.model = index;
        self.effort = 0;
        if !self.filtered.is_empty() {
            self.models.scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }

    pub(super) fn filter(&mut self, query: &str) {
        if !self.in_models {
            return;
        }
        let previous = self.filtered.get(self.model).copied();
        let needle = query.to_lowercase();
        self.filtered = Rc::new(
            self.groups[self.group]
                .models
                .iter()
                .enumerate()
                .filter_map(|(i, m)| m.name.to_lowercase().contains(&needle).then_some(i))
                .collect(),
        );
        if let Some(i) = self.filtered.iter().position(|&i| Some(i) == previous) {
            self.model = i;
            self.models.scroll_to_item(i, ScrollStrategy::Nearest);
        } else {
            self.select(0);
        }
    }

    fn choice(&self) -> Option<(Route, bool)> {
        let model = self.selected()?;
        let mut route = model.route.clone();
        let effort = model.options.get(self.effort)?;
        if let Effort::Fixed(level) = effort {
            route.model.as_mut()?.reasoning_effort = Some(level.clone());
        }
        Some((route, *effort == Effort::Bot))
    }

    fn validated(&self, sheet: &Sheet, desktop: &Desktop) -> Result<(Route, bool), &'static str> {
        let (route, dynamic) = self.choice().ok_or(tr("请选择模型", "Select a model"))?;
        if self.replace.is_none() && sheet.routes.len() >= e_runtime::bot::MAX_CHOICES {
            return Err(tr(
                "已达上限，请替换或移除模型。",
                "List full. Replace or remove a model.",
            ));
        }
        if !available(&desktop.efforts, &route, dynamic) {
            return Err(tr(
                "模型目录已变化，请重新选择。",
                "Catalog changed. Reopen the picker.",
            ));
        }
        if sheet
            .routes
            .iter()
            .enumerate()
            .any(|(i, d)| Some(i) != self.replace && d.route == route && d.bot_decides == dynamic)
        {
            return Err(tr(
                "已有相同模型和思考强度",
                "Model and effort already listed",
            ));
        }
        Ok((route, dynamic))
    }

    pub(super) fn heading(&self) -> (&'static str, &'static str) {
        let title = if self.replace.is_some() {
            tr("替换委派模型", "Replace assignment model")
        } else {
            tr("添加委派模型", "Add assignment model")
        };
        let help = if self.in_models {
            tr(
                "选择模型和思考强度。选「Bot 决定」时，Bot 会按任务选择模型支持的强度。",
                "Choose an effort or let the Bot pick a supported level for each task.",
            )
        } else {
            tr(
                "选择 Agent 下的供应商。",
                "Choose a provider under an agent.",
            )
        };
        (title, help)
    }
}

impl Desktop {
    pub(in crate::ui) fn bot_picking(&self) -> Option<bool> {
        self.bot_ui
            .sheet
            .as_ref()
            .filter(|s| s.page == Page::PickRoute)
            .map(|s| s.picker.in_models)
    }

    pub(crate) fn offer_bot_routes(&mut self, k: Key, w: &mut Window, cx: &mut Cx) {
        if self
            .bots
            .routes
            .iter()
            .any(|c| c.enabled && available(&self.efforts, &c.route, c.bot_decides))
        {
            return;
        }
        self.open_bot_profile(k, false, w, cx);
        if let Some(sheet) = &mut self.bot_ui.sheet {
            sheet.page = Page::Routes;
            sheet.setup = true;
        }
    }

    pub(super) fn pick_route(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Cx) {
        let Some(sheet) = &mut self.bot_ui.sheet else {
            return;
        };
        sheet.picker = Picker::new(
            &self.efforts,
            index,
            index.and_then(|i| sheet.routes.get(i)),
        );
        sheet.page = Page::PickRoute;
        w.focus(&self.focus, cx);
    }

    fn pick_provider(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(sheet) = &mut self.bot_ui.sheet else {
            return;
        };
        let p = &mut sheet.picker;
        if index >= p.groups.len() {
            return;
        }
        p.group = index;
        p.in_models = true;
        p.filtered = Rc::default();
        p.models = UniformListScrollHandle::new();
        p.filter("");
        if let Some(draft) = p.replace.and_then(|i| sheet.routes.get(i))
            && let Some(i) = p.groups[index]
                .models
                .iter()
                .position(|m| same_model(&m.route, &draft.route))
        {
            p.select(i);
            let selected = if draft.bot_decides {
                Effort::Bot
            } else {
                draft
                    .route
                    .model
                    .as_ref()
                    .and_then(|m| m.reasoning_effort.clone())
                    .map_or(Effort::Native, Effort::Fixed)
            };
            p.effort = p.groups[index].models[i]
                .options
                .iter()
                .position(|e| *e == selected)
                .unwrap_or(usize::MAX);
        }
        sheet.search.update(cx, |field, cx| {
            field.set_value("", w, cx);
            field.focus(w, cx);
        });
    }

    fn confirm_route(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(sheet) = &self.bot_ui.sheet else {
            return;
        };
        let Ok((route, bot_decides)) = sheet.picker.validated(sheet, self) else {
            return;
        };
        let sheet = self.bot_ui.sheet.as_mut().unwrap();
        if let Some(index) = sheet.picker.replace {
            let Some(draft) = sheet.routes.get_mut(index) else {
                return;
            };
            draft.route = route;
            draft.bot_decides = bot_decides;
            sheet.scroll.scroll_to_item(index);
        } else {
            sheet.routes.insert(
                0,
                RouteDraft {
                    route,
                    bot_decides,
                    enabled: true,
                    note: input(String::new(), w, cx),
                },
            );
            sheet.scroll.scroll_to_item(0);
        }
        self.close_bot_page(w, cx);
    }

    pub(super) fn close_bot_page(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(sheet) = &mut self.bot_ui.sheet
            && sheet.page == Page::PickRoute
        {
            sheet.page = Page::Routes;
            sheet.picker = Picker::default();
            w.focus(&self.focus, cx);
        } else {
            self.dismiss_menu(w, cx);
        }
    }

    pub(super) fn picker_back(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(sheet) = &mut self.bot_ui.sheet
            && sheet.picker.in_models
        {
            sheet.picker.in_models = false;
            sheet.picker.providers.scroll_to_item(sheet.picker.group);
            w.focus(&self.focus, cx);
        } else {
            self.close_bot_page(w, cx);
        }
    }

    pub(in crate::ui) fn bot_picker_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let Some(sheet) = self
            .bot_ui
            .sheet
            .as_mut()
            .filter(|s| s.page == Page::PickRoute)
        else {
            return false;
        };
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if m.alt && key == "left" {
            if !e.is_held {
                self.picker_back(w, cx);
            }
            return true;
        }
        if m.control || m.platform || m.alt {
            return false;
        }
        let p = &mut sheet.picker;
        let cycle = |i: usize, n: usize| {
            if key == "up" || m.shift {
                (i.min(n) + n - 1) % n
            } else {
                (i.min(n) + 1) % n
            }
        };
        match key {
            "escape" if !e.is_held => self.close_bot_page(w, cx),
            "enter" if !e.is_held => {
                let i = p.group;
                if p.in_models {
                    self.confirm_route(w, cx);
                } else {
                    self.pick_provider(i, w, cx);
                }
            }
            "up" | "down" if p.in_models && !p.filtered.is_empty() => {
                if p.filtered.len() > 1 {
                    p.select(cycle(p.model, p.filtered.len()));
                }
            }
            "up" | "down" if !p.in_models && !p.groups.is_empty() => {
                p.group = cycle(p.group, p.groups.len());
                p.providers.scroll_to_item(p.group);
            }
            "tab" if p.in_models => {
                if let Some(model) = p.selected() {
                    p.effort = cycle(p.effort, model.options.len());
                }
            }
            _ => return false,
        }
        true
    }
}

impl Picker {
    pub(super) fn panel(
        &self,
        sheet: &Sheet,
        desktop: &Desktop,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let c = crate::theme::colors(cx);
        let mut body = column().min_h_0().gap(px(10.));
        let mut footer = row().flex_none().gap(px(8.)).justify_end();
        if self.in_models {
            let group = &self.groups[self.group];
            let label = format!("{}  /  {}", group.backend.display_name(), group.provider);
            body = body
                .child(
                    row()
                        .flex_none()
                        .gap(px(7.))
                        .child(
                            agent_mark(group.backend)
                                .size(px(16.))
                                .text_color(rgb(c.text_secondary)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(label)),
                )
                .child(field(&sheet.search, tr("搜索模型", "Search models"), cx));
            let models = group.models.clone();
            let filtered = self.filtered.clone();
            let selected = self.model;
            let select = Rc::new(cx.listener(|s, i: &usize, _, cx| {
                if let Some(sheet) = &mut s.bot_ui.sheet
                    && sheet.picker.model != *i
                {
                    sheet.picker.select(*i);
                    cx.notify();
                }
            }));
            let radius = crate::theme::radius(cx).sm;
            let list = uniform_list("bot-model-list", filtered.len(), move |range, _, _| {
                range
                    .map(|i| {
                        let select = select.clone();
                        let name = &models[filtered[i]].name;
                        row()
                            .id(("bot-model", i))
                            .w_full()
                            .h(px(32.))
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(radius.into()))
                            .cursor_pointer()
                            .hover(|r| r.bg(rgb(c.active).opacity(0.55)))
                            .when(i == selected, |r| {
                                r.bg(rgb(c.active)).text_color(rgb(c.accent))
                            })
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .when(i == selected, |r| r.child(glyph(Glyph::Check, 14.)))
                            .tooltip(tooltip(name.clone()))
                            .on_click(move |_, w, cx| {
                                cx.stop_propagation();
                                select(&i, w, cx);
                            })
                    })
                    .collect()
            })
            .track_scroll(&self.models)
            .size_full();
            body = body.child(
                column()
                    .min_h_0()
                    .h(px(160.))
                    .when(self.filtered.is_empty(), |r| {
                        r.child(description(tr("没有匹配的模型", "No matching models"), cx))
                    })
                    .child(list),
            );
            if let Some(model) = self.selected() {
                let mut choices = row().gap(px(5.)).flex_wrap();
                for (i, effort) in model.options.iter().enumerate() {
                    let selected = self.effort == i;
                    choices = choices.child(
                        ghost_button(w, cx, ("bot-effort", i))
                            .when(selected, |b| b.bg(rgb(c.active)).text_color(rgb(c.accent)))
                            .child(effort.label().to_owned())
                            .when(
                                group.backend == BackendId::Codex
                                    && matches!(effort, Effort::Fixed(id) if id == "persistent"),
                                |b| b.child(tr("∞ 长任务", "∞ Long tasks")),
                            )
                            .on_click(click(cx, move |s, _, _| {
                                if let Some(sheet) = &mut s.bot_ui.sheet {
                                    sheet.picker.effort = i;
                                }
                            })),
                    );
                }
                body = body.child(
                    column()
                        .flex_none()
                        .gap(px(5.))
                        .child(description(tr("思考强度", "Reasoning effort"), cx))
                        .child(
                            div()
                                .id("bot-effort-scroll")
                                .max_h(px(96.))
                                .overflow_y_scroll()
                                .child(choices),
                        ),
                );
            }
            if let Err(message) = self.validated(sheet, desktop) {
                footer = footer.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(c.warning))
                        .child(message),
                );
            }
        } else {
            let mut providers = column()
                .min_h_0()
                .id("bot-providers")
                .overflow_y_scroll()
                .track_scroll(&self.providers);
            if self.groups.is_empty() {
                providers = providers.child(description(
                    tr(
                        "未找到模型，请检查已启用的 Agent 和模型目录。",
                        "No models found. Check enabled agents and catalogs.",
                    ),
                    cx,
                ));
            }
            for (i, group) in self.groups.iter().enumerate() {
                let mut block = column().flex_none();
                if i == 0 || self.groups[i - 1].backend != group.backend {
                    block = block.child(
                        row()
                            .py(px(7.))
                            .gap(px(7.))
                            .text_color(rgb(c.text_secondary))
                            .child(
                                agent_mark(group.backend)
                                    .size(px(15.))
                                    .text_color(rgb(c.text_secondary)),
                            )
                            .child(group.backend.display_name()),
                    );
                }
                providers = providers.child(
                    block.child(
                        ghost_button(w, cx, ("bot-provider", i))
                            .w_full()
                            .min_h(px(34.))
                            .gap(px(8.))
                            .when(self.group == i, |b| {
                                b.bg(rgb(c.active)).text_color(rgb(c.accent))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(group.provider.clone()),
                            )
                            .child(group.models.len().to_string())
                            .child(glyph(Glyph::ChevronRight, 14.))
                            .tooltip(tooltip(group.provider.clone()))
                            .on_click(click(cx, move |s, w, cx| s.pick_provider(i, w, cx))),
                    ),
                );
            }
            body = body.child(providers);
        }
        footer = footer.child(
            ghost_button(w, cx, "bot-picker-cancel")
                .child(tr("取消", "Cancel"))
                .on_click(click(cx, |s, w, cx| s.close_bot_page(w, cx))),
        );
        if self.in_models {
            let valid = self.validated(sheet, desktop).is_ok();
            footer = footer.child(
                button_with(w, cx, "bot-picker-confirm", Variant::Primary)
                    .child(tr("确认", "Confirm"))
                    .when(!valid, |b| b.opacity(0.45))
                    .when(valid, |b| {
                        b.on_click(click(cx, |s, w, cx| s.confirm_route(w, cx)))
                    }),
            );
        }
        body.child(footer)
    }
}
