use super::*;
use crate::motion::SlidingHighlights;
use crate::port::{Discovery, ModelPreference};

#[derive(Default)]
pub(crate) struct ModelPicker {
    pub(super) return_to_editor: bool,
    groups: Vec<Vec<usize>>,
    highlights: std::cell::RefCell<Option<SlidingHighlights<usize>>>,
    keyboard_at: Option<Point<Pixels>>,
    provider: usize,
    model: usize,
    focused: Option<Route>,
    in_models: bool,
    actions: Option<(Point<Pixels>, usize, Instant)>,
    agents_menu: Option<AgentMenu>,
    capture: bool,
    providers_scroll: ScrollHandle,
    pub(super) models_scroll: ScrollHandle,
    provider_revision: usize,
    model_revision: usize,
    models_at: Option<Instant>,
}

struct AgentMenu {
    pos: Point<Pixels>,
    index: usize,
    opened: Instant,
    native: Vec<BackendId>,
}

fn provider(r: &Route) -> Option<&str> {
    r.model.as_ref().map(|m| m.provider.as_str())
}

fn step(i: usize, n: usize, up: bool) -> usize {
    if up { (i + n - 1) % n } else { (i + 1) % n }
}

impl ModelPicker {
    fn hovered(&self, w: &Window) -> Option<usize> {
        if self.keyboard_at == Some(w.mouse_position()) {
            return None;
        }
        self.highlights.borrow().as_ref()?.hovered()
    }

    pub(super) fn navigate(&mut self, w: &Window) {
        self.keyboard_at = Some(w.mouse_position());
    }

    pub(super) fn open(routes: &[Route], current: &Route) -> Self {
        let mut picker = Self {
            focused: Some(current.clone()),
            in_models: true,
            ..Default::default()
        };
        picker.refresh(routes);
        picker
    }

    pub(crate) fn refresh(&mut self, routes: &[Route]) {
        self.provider_revision = self.provider_revision.wrapping_add(1);
        self.model_revision = self.model_revision.wrapping_add(1);
        self.groups.clear();
        let mut backends = BackendId::ALL;
        backends.sort_by_key(|&id| id == BackendId::Dsh);
        for backend in backends {
            let mut providers = std::collections::BTreeMap::<_, Vec<usize>>::new();
            for (i, r) in routes
                .iter()
                .enumerate()
                .filter(|(_, r)| r.backend == backend && r.model.is_some())
            {
                providers.entry(provider(r)).or_default().push(i);
            }
            if providers.is_empty()
                && let Some(i) = routes
                    .iter()
                    .position(|r| r.backend == backend && r.model.is_none())
            {
                self.groups.push(vec![i]);
            }
            for mut group in providers.into_values() {
                group.sort_by_key(|&i| routes[i].model.as_ref().map(|m| &m.model));
                self.groups.push(group);
            }
        }
        let found = self.groups.iter().enumerate().find_map(|(i, g)| {
            g.iter()
                .position(|&j| {
                    self.focused
                        .as_ref()
                        .is_some_and(|r| same_model(r, &routes[j]))
                })
                .map(|j| (i, j))
        });
        if found.is_none() {
            self.actions = None;
            self.capture = false;
            self.in_models = false;
        }
        if self.groups.is_empty() {
            self.focused = None;
        } else {
            let (i, j) = found.unwrap_or_else(|| {
                let i = self
                    .groups
                    .iter()
                    .position(|g| {
                        self.focused
                            .as_ref()
                            .is_some_and(|r| routes[g[0]].backend == r.backend)
                    })
                    .unwrap_or_default();
                (i, 0)
            });
            self.focus(routes, i, j);
        }
    }

    fn focus(&mut self, routes: &[Route], i: usize, j: usize) {
        if self.provider != i {
            self.model_revision = self.model_revision.wrapping_add(1);
            self.models_at = Some(Instant::now());
            self.models_scroll = ScrollHandle::new();
        }
        self.provider = i;
        self.model = j;
        self.focused = self
            .groups
            .get(i)
            .and_then(|g| g.get(j))
            .map(|&index| routes[index].clone());
        self.providers_scroll.scroll_to_item(i);
        self.models_scroll.scroll_to_item(j);
    }
}

impl Desktop {
    fn startup_target(&self, w: &Window) -> Option<&Route> {
        let p = &self.picker;
        let index = p.hovered(w).or(p.in_models.then_some(p.model))?;
        let route = self.models.get(*p.groups.get(p.provider)?.get(index)?)?;
        route.model.as_ref().map(|_| route)
    }

    fn effort_target(&self, k: Key, w: &Window) -> Option<(&Route, &String)> {
        let index = self
            .picker
            .hovered(w)
            .unwrap_or(self.menu_index)
            .checked_sub(1)?;
        let chat = self.chats.get(&k)?;
        let (route, levels) = self
            .efforts
            .iter()
            .find(|(r, _)| same_model(r, chat.route()))?;
        Some((route, levels.get(index)?))
    }

    pub(in crate::ui) fn picker_hints(&self, menu: Menu, w: &Window, hints: &mut hints::Hints) {
        let p = &self.picker;
        let default = |set| {
            if set {
                tr("取消默认", "Clear default")
            } else {
                tr("设为默认", "Set default")
            }
        };
        if let Menu::Effort(k) = menu {
            hints.menu(tr("思考强度", "Effort"));
            if let Some((route, level)) = self.effort_target(k, w) {
                hints.key(
                    "Shift+D",
                    default(
                        route
                            .model
                            .as_ref()
                            .and_then(|m| m.reasoning_effort.as_ref())
                            == Some(level),
                    ),
                );
            }
        } else if p.capture {
            hints.name = tr("模型标记", "Model mark");
            hints.key("a–z", tr("设置标记", "Assign"));
            hints.cancel();
        } else if p.actions.is_some() {
            hints.menu(tr("模型操作", "Model actions"));
        } else if p.groups.is_empty() {
            hints.close();
        } else {
            hints.name = if p.in_models {
                tr("模型", "Model")
            } else {
                tr("提供商", "Provider")
            };
            hints.key("↑↓", tr("选择", "Select"));
            if p.in_models {
                hints.key("Enter", tr("确认", "Confirm"));
                hints.key("←", tr("返回", "Back"));
            } else {
                hints.key("→ / Enter", tr("模型列表", "Models"));
            }
            hints.close();
            if let Some(route) = self.startup_target(w) {
                hints.key(
                    "Shift+D",
                    default(self.startup.as_ref().is_some_and(|s| same_model(s, route))),
                );
            }
            if p.in_models && p.focused.as_ref().is_some_and(|r| r.model.is_some()) {
                hints.key("A–C/E–Z", tr("标记", "Mark"));
            }
            if !self.marks.is_empty() {
                hints.key("a–z", tr("快速选择", "Quick pick"));
            }
        }
    }

    fn mark_for(&self, route: &Route) -> Option<char> {
        self.marks
            .iter()
            .find(|(_, r)| same_model(r, route))
            .map(|(letter, _)| *letter)
    }

    fn preference(&mut self, letter: Option<char>) {
        if let Some(r) = self.picker.focused.clone().filter(|r| r.model.is_some()) {
            self.dispatch(Command::Preference(
                r,
                letter.map_or(ModelPreference::Startup, ModelPreference::Mark),
            ));
        }
    }

    fn model_action(&mut self, i: usize) {
        self.picker.actions = None;
        match i {
            0 => self.preference(None),
            1 => self.picker.capture = true,
            2 => {
                if let Some(letter) = self.picker.focused.as_ref().and_then(|r| self.mark_for(r)) {
                    self.preference(Some(letter))
                }
            }
            _ => {}
        }
    }

    fn native_choices(&self) -> impl Iterator<Item = &Route> {
        self.models.iter().filter(|r| {
            r.model.is_none()
                && (matches!(r.backend, BackendId::Claude | BackendId::Cursor)
                    || !self
                        .models
                        .iter()
                        .any(|m| m.backend == r.backend && m.model.is_some()))
        })
    }

    fn agent_action(&mut self, k: Key, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(menu) = self.picker.agents_menu.take() else {
            return;
        };
        if index == 0 {
            self.popup(Menu::Settings, w, cx);
            self.menu_index = settings::AGENTS;
        } else if let Some(&backend) = menu.native.get(index - 1)
            && self
                .models
                .iter()
                .any(|r| r.backend == backend && r.model.is_none())
        {
            self.execute(
                Op::Model(
                    k,
                    Route {
                        backend,
                        model: None,
                    },
                ),
                w,
                cx,
            );
        }
    }

    pub(super) fn model_key(&mut self, k: Key, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        let key = e.keystroke.key.as_str();
        let mods = e.keystroke.modifiers;
        if mods.control || mods.platform || mods.alt || e.is_held && !matches!(key, "up" | "down") {
            return;
        }
        if let Some(menu) = &mut self.picker.agents_menu {
            let i = menu.index;
            match key {
                "escape" => self.picker.agents_menu = None,
                "up" | "down" => menu.index = step(i, menu.native.len() + 1, key == "up"),
                "enter" => self.agent_action(k, i, w, cx),
                _ => {}
            }
            return;
        }
        if key == "escape" {
            if self.picker.capture {
                self.picker.capture = false;
            } else if self.picker.actions.take().is_none() {
                self.dismiss_menu(w, cx);
            }
            return;
        }
        if self.picker.groups.is_empty() {
            return;
        }
        let Some(route) = self.picker.focused.clone() else {
            return;
        };
        let mark = self.mark_for(&route);
        if let Some((_, i, _)) = &mut self.picker.actions {
            match key {
                "up" | "down" => *i = step(*i, 2 + usize::from(mark.is_some()), key == "up"),
                "enter" => {
                    let selected = *i;
                    self.model_action(selected);
                }
                _ => {}
            }
            return;
        }
        if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
            let letter = (key.as_bytes()[0] as char).to_ascii_lowercase();
            let upper = mods.shift
                || key.as_bytes()[0].is_ascii_uppercase()
                || e.keystroke
                    .key_char
                    .as_deref()
                    .is_some_and(|c| c.as_bytes().first().is_some_and(u8::is_ascii_uppercase));
            if self.picker.capture {
                if !upper {
                    self.picker.capture = false;
                    if mark != Some(letter) {
                        self.preference(Some(letter));
                    }
                }
            } else if mods.shift && letter == 'd' {
                if let Some(route) = self.startup_target(w) {
                    self.dispatch(Command::Preference(route.clone(), ModelPreference::Startup));
                }
            } else if upper {
                if self.picker.in_models {
                    self.preference(Some(letter));
                }
            } else if let Some((_, target)) = self.marks.iter().find(|(c, _)| *c == letter)
                && let Some(r) = self.models.iter().find(|r| same_model(r, target))
            {
                self.execute(Op::Model(k, r.clone()), w, cx);
            }
            return;
        }
        if self.picker.capture {
            return;
        }
        let p = &mut self.picker;
        if matches!(key, "up" | "down" | "left" | "right" | "enter") {
            p.navigate(w);
        }
        match key {
            "up" | "down" => {
                if p.in_models {
                    p.focus(
                        &self.models,
                        p.provider,
                        step(p.model, p.groups[p.provider].len(), key == "up"),
                    );
                } else {
                    p.focus(
                        &self.models,
                        step(p.provider, p.groups.len(), key == "up"),
                        0,
                    );
                }
            }
            "left" => p.in_models = false,
            "enter" if p.in_models => self.execute(Op::Model(k, route), w, cx),
            "right" | "enter" => p.in_models = true,
            _ => {}
        }
    }

    pub(super) fn toggle_effort_default(&mut self, k: Key, w: &Window) {
        if let Some((route, level)) = self.effort_target(k, w) {
            self.dispatch(Command::Preference(
                route.clone(),
                ModelPreference::Effort(level.clone()),
            ));
        }
    }

    fn picker_backdrop(&self, cx: &Cx) -> Div {
        // Dismiss before the clicked control handles focus. The popup occludes this layer.
        div()
            .absolute()
            .inset_0()
            .capture_any_mouse_down(cx.listener(|s, e: &MouseDownEvent, w, cx| {
                if s.picker.capture {
                    s.picker.capture = false;
                    cx.stop_propagation();
                    cx.notify();
                } else if e.button != MouseButton::Left
                    || !s
                        .picker_buttons
                        .iter()
                        .any(|(_, b)| b.contains(&e.position))
                {
                    s.dismiss_menu(w, cx);
                }
            }))
    }

    pub(super) fn effort_popup(
        &self,
        k: Key,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &Cx,
    ) -> AnyElement {
        let colors = crate::theme::colors(cx);
        let rows = self.options(Menu::Effort(k), cx);
        let choices = self.chats.get(&k).and_then(|chat| {
            self.efforts
                .iter()
                .find(|(r, _)| same_model(r, chat.route()))
        });
        let default = choices.and_then(|(r, _)| r.model.as_ref()?.reasoning_effort.as_ref());
        let persistent_row = choices
            .filter(|(route, _)| route.backend == BackendId::Codex)
            .and_then(|_| {
                rows.iter().position(
                    |(_, op)| matches!(op, Op::Effort(_, Some(level)) if level == "persistent"),
                )
            });
        let scroll = &self.picker.models_scroll;
        let highlight = SlidingHighlights::new(("effort-highlight", k), Some(self.menu_index), w);
        let radius = px(crate::theme::radius(cx).sm.into());
        let height = px(32.).max(w.rem_size() * 1.25 + px(6.));
        let preferred = height * rows.len() as f32 + px(28.);
        let mut list = column()
            .id(("effort-list", k))
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll);
        for (i, (label, op)) in rows.into_iter().enumerate() {
            let marked = matches!(&op, Op::Effort(_, Some(level)) if Some(level) == default);
            list = list.child(
                highlight
                    .item(i, row().id(("effort-row", i)))
                    .h(height)
                    .flex_shrink_0()
                    .rounded(radius)
                    .px(px(9.))
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(15.))
                            .flex_shrink_0()
                            .when(op.checked(self), |b| {
                                b.child(glyph(Glyph::Check, 14.).text_color(rgb(colors.accent)))
                            }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(persistent_row == Some(i), |b| {
                        b.child(note(tr("∞ 长任务", "∞ Long tasks"), colors.text_secondary))
                    })
                    .when(marked, |b| {
                        b.child(note(tr("默认", "Default"), colors.accent))
                    })
                    .on_click(click(cx, move |s, w, cx| s.execute(op.clone(), w, cx))),
            );
        }
        let content = column()
            .size_full()
            .text_size(type_size(13.))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(highlight.paint(
                        rgb(colors.hover).opacity(NAV_HOVER),
                        rgb(colors.activity),
                        radius,
                        Some(scroll.clone()),
                        true,
                    ))
                    .child(list),
            )
            .child(
                div()
                    .h(px(28.))
                    .px(px(9.))
                    .pt(px(5.))
                    .text_size(type_size(12.))
                    .text_color(rgb(colors.text_secondary))
                    .child(tr("Shift+D 设置或取消默认", "Shift+D toggle default")),
            );
        self.picker.highlights.replace(Some(highlight));
        let list = options_popup("effort-picker", Vec::new(), self.opened_menu, None)
            .above(anchor, px(PICKER_HEIGHT))
            .header(
                content,
                size(
                    w.rem_size() * if persistent_row.is_some() { 18. } else { 14. },
                    preferred
                        .min(px(410.))
                        .min(
                            anchor
                                .y
                                .max(w.viewport_size().height - anchor.y - px(PICKER_HEIGHT))
                                - px(24.),
                        )
                        .max(px(70.)),
                ),
            );
        div()
            .absolute()
            .inset_0()
            .child(self.picker_backdrop(cx))
            .child(list)
            .into_any_element()
    }

    pub(super) fn model_popup(
        &self,
        k: Key,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &Cx,
    ) -> Div {
        let colors = crate::theme::colors(cx);
        let radius = crate::theme::radius(cx);
        let p = &self.picker;
        let current = self.chats.get(&k).map(|c| c.route());
        let providers_highlight = crate::motion::SlidingHighlights::new(
            ("providers-highlight", p.provider_revision),
            (!p.in_models && !p.groups.is_empty()).then_some(p.provider),
            w,
        );
        let mut providers = column()
            .id(("providers", p.provider_revision))
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&p.providers_scroll);
        if p.groups.is_empty() {
            providers = providers.child(
                div()
                    .p(px(9.))
                    .text_color(rgb(colors.text_secondary))
                    .child(tr("暂无可用选项", "No options available")),
            );
        }
        let mut previous = None;
        for (i, group) in p.groups.iter().enumerate() {
            let route = &self.models[group[0]];
            let mut block = column().flex_shrink_0();
            if previous != Some(route.backend) {
                let status = self.discovery.get(&route.backend);
                block = block.child(
                    row()
                        .px(px(9.))
                        .py(px(6.))
                        .gap(px(6.))
                        .text_size(type_size(11.))
                        .text_color(rgb(colors.text_muted))
                        .child(
                            agent_mark(route.backend)
                                .size(type_size(13.))
                                .text_color(rgb(colors.text_muted)),
                        )
                        .child(div().min_w_0().flex_1().truncate().child(
                            if matches!(route.backend, BackendId::Claude | BackendId::Cursor) {
                                route.backend.display_name().to_owned()
                            } else {
                                route.backend.name().to_ascii_uppercase()
                            },
                        ))
                        .when(status == Some(&Discovery::Checking), |b| {
                            b.child(if route.model.is_some() {
                                tr("刷新中…", "Refreshing…")
                            } else {
                                tr("获取中…", "Fetching…")
                            })
                        })
                        .when(matches!(status, Some(Discovery::Failed(_))), |b| {
                            b.child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(rgb(colors.accent))
                                    .child(tr("失败", "Failed")),
                            )
                        }),
                );
                previous = Some(route.backend);
            }
            let label = provider(route).unwrap_or(route.backend.name()).to_owned();
            providers = providers.child(
                block.child(
                    providers_highlight
                        .item(i, row().id(("provider", i)))
                        .min_h(px(30.))
                        .rounded(px(radius.sm.into()))
                        .px(px(9.))
                        .cursor_pointer()
                        .when(i == p.provider, |b| b.text_color(rgb(colors.accent)))
                        .child(div().truncate().child(label))
                        .on_click(click(cx, move |s, _, _| {
                            if !s.picker.capture && i < s.picker.groups.len() {
                                s.picker.focus(&s.models, i, 0);
                                s.picker.in_models = true;
                            }
                        })),
                ),
            );
        }
        let model_highlight = crate::motion::SlidingHighlights::new(
            ("models-highlight", p.model_revision),
            (p.in_models && !p.groups.is_empty()).then_some(p.model),
            w,
        );
        let mut models = column()
            .id(("models", p.model_revision))
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&p.models_scroll);
        for (j, &idx) in p.groups.get(p.provider).into_iter().flatten().enumerate() {
            let r = &self.models[idx];
            let checked = current.is_some_and(|c| same_model(c, r));
            let new_chat = !cfg!(windows)
                && !checked
                && (r.backend == BackendId::Dsh
                    || current.is_some_and(|c| c.backend == BackendId::Dsh));
            let label = r.model.as_ref().map_or_else(
                || tr("原生默认模型", "Native default").to_owned(),
                |model| model.model.clone(),
            );
            let route = r.clone();
            let capture = p.capture && j == p.model;
            let mut line = model_highlight
                .item(j, row().id(("model-row", j)))
                .flex_shrink_0()
                .min_h(px(32.))
                .gap(px(6.))
                .px(px(5.))
                .rounded(px(radius.sm.into()))
                .cursor_pointer()
                .child(div().w(px(15.)).flex_shrink_0().when(checked, |b| {
                    b.child(glyph(Glyph::Check, 14.).text_color(rgb(colors.accent)))
                }))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(new_chat, |b| {
                    b.child(note(tr("新会话", "New chat"), colors.text_secondary))
                })
                .on_click(click(cx, move |s, w, cx| {
                    if !s.picker.capture
                        && let Some(r) = s.models.iter().find(|r| same_model(r, &route))
                    {
                        s.execute(Op::Model(k, r.clone()), w, cx);
                    }
                }));
            if capture {
                line = line.child(note(tr("按下 a–z", "Press a–z"), colors.accent));
            } else if let Some(model) = &r.model {
                if let Some(effort) = &model.reasoning_effort {
                    line = line.child(note(effort.clone(), colors.text_secondary));
                }
                if self.startup.as_ref().is_some_and(|s| same_model(s, r)) {
                    line = line.child(note(tr("默认", "Default"), colors.accent));
                }
                if let Some(letter) = self.mark_for(r) {
                    line = line.child(
                        note(format!("[{letter}]"), colors.text)
                            .font(mono_font(cx))
                            .text_size(mono(cx, 12.)),
                    );
                }
                let target = r.clone();
                let (more, over) = interactive(("model-more", idx), w, cx);
                line = line.child(
                    more.size(px(24.))
                        .justify_center()
                        .rounded(px(radius.sm.into()))
                        .text_color(mix(colors.text_secondary, colors.text, over))
                        .bg(rgb(colors.panel).opacity(over))
                        .aria_label(tr("模型选项", "Model options"))
                        .child(glyph(Glyph::Ellipsis, 16.))
                        .on_click(click(cx, move |s, w, _| {
                            let p = &mut s.picker;
                            if !p.capture
                                && let Some(j) = p.groups.get(p.provider).and_then(|g| {
                                    g.iter()
                                        .position(|&idx| same_model(&s.models[idx], &target))
                                })
                            {
                                p.focus(&s.models, p.provider, j);
                                p.in_models = true;
                                p.actions = Some((w.mouse_position(), 0, Instant::now()));
                            }
                        })),
                );
            }
            models = models.child(line);
        }
        let header = |label| {
            div()
                .flex_shrink_0()
                .h(px(29.))
                .px(px(9.))
                .text_color(rgb(colors.text_secondary))
                .child(label)
        };
        let mut model_header = row().child(header(tr("模型", "Models")));
        if let Some(route) = &p.focused
            && let Some(&state) = self.discovery.get(&route.backend)
            && state != Discovery::Ready
        {
            let id = route.backend;
            let cached = route.model.is_some();
            let message = match state {
                Discovery::Checking if cached => tr("正在刷新…", "Refreshing…"),
                Discovery::Checking => tr("正在获取模型…", "Fetching models…"),
                Discovery::Failed(_) if cached => {
                    tr("刷新失败，使用缓存", "Refresh failed · saved models")
                }
                Discovery::Failed(e_runtime::RuntimeErrorKind::Unsupported) => {
                    tr("CLI 版本或格式不支持", "Unsupported CLI or format")
                }
                Discovery::Failed(e_runtime::RuntimeErrorKind::Rejected) => {
                    tr("请检查 CLI 安装和配置", "Check CLI setup")
                }
                Discovery::Failed(_) => {
                    tr("获取失败，请检查连接和登录", "Check connection and login")
                }
                Discovery::Empty => tr("未找到模型", "No models found"),
                Discovery::Ready => unreachable!(),
            };
            model_header = model_header
                .pr(px(9.))
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(type_size(12.))
                        .text_color(rgb(colors.text_secondary))
                        .child(message),
                )
                .when(state != Discovery::Checking, |b| {
                    b.child(
                        note(tr("重试", "Retry"), colors.accent)
                            .id("retry-discovery")
                            .cursor_pointer()
                            .on_click(click(cx, move |s, _, _| {
                                s.dispatch(Command::RetryDiscovery(id));
                            })),
                    )
                });
        }
        let opacity = effects::entrance(p.models_at, 150., w, cx);
        let columns = row()
            .items_start()
            .min_h_0()
            .flex_1()
            .gap(px(7.))
            .child(
                column()
                    .h_full()
                    .w(relative(0.31))
                    .child(
                        row()
                            .justify_between()
                            .child(header(tr("供应商", "Providers")))
                            .child(
                                tool(
                                    w,
                                    cx,
                                    "provider-more",
                                    Glyph::Ellipsis,
                                    tr("管理 Agent", "Manage agents"),
                                )
                                .on_click(click(cx, |s, w, _| {
                                    s.picker.actions = None;
                                    s.picker.capture = false;
                                    s.picker.agents_menu = Some(AgentMenu {
                                        pos: w.mouse_position(),
                                        index: 0,
                                        opened: Instant::now(),
                                        native: s.native_choices().map(|r| r.backend).collect(),
                                    });
                                })),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(providers_highlight.paint(
                                rgb(colors.hover).opacity(NAV_HOVER),
                                rgb(colors.activity),
                                px(radius.sm.into()),
                                Some(p.providers_scroll.clone()),
                                true,
                            ))
                            .child(providers),
                    ),
            )
            .child(div().h_full().w(px(1.)).bg(rgb(colors.hover)))
            .child(
                column().h_full().flex_1().child(model_header).child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .opacity(0.55 + 0.45 * opacity)
                        .child(model_highlight.paint(
                            rgb(colors.hover).opacity(NAV_HOVER),
                            rgb(colors.activity),
                            px(radius.sm.into()),
                            Some(p.models_scroll.clone()),
                            true,
                        ))
                        .child(models),
                ),
            );
        p.highlights.replace(Some(model_highlight));
        let content = column()
            .text_size(type_size(13.))
            .size_full()
            .p(px(5.))
            .child(columns)
            .child(
                div()
                    .mt(px(7.))
                    .px(px(9.))
                    .text_size(type_size(12.))
                    .text_color(rgb(colors.text_secondary))
                    .truncate()
                    .child(if p.focused.as_ref().is_some_and(|r| r.model.is_none()) {
                        tr(
                            "使用 Agent 的原生默认模型",
                            "Use the agent’s native default model",
                        )
                    } else if p.capture {
                        tr(
                            "按小写字母设置标记  ·  Esc 取消",
                            "Press a lowercase letter to assign  ·  Esc to cancel",
                        )
                    } else {
                        tr(
                            "A–C / E–Z 标记  ·  a–z 切换  ·  Shift+D 默认",
                            "A–C / E–Z mark  ·  a–z switch  ·  Shift+D default",
                        )
                    }),
            );
        let height = (anchor
            .y
            .max(w.viewport_size().height - anchor.y - px(PICKER_HEIGHT))
            - px(24.))
        .clamp(px(110.), px(360.));
        let list = options_popup("model-picker", Vec::new(), self.opened_menu, None)
            .above(anchor, px(PICKER_HEIGHT))
            .header(content, size(px(570.), height));
        let mut root = div()
            .absolute()
            .inset_0()
            .child(self.picker_backdrop(cx))
            .child(list);
        if let Some(menu) = &p.agents_menu {
            let mut rows = vec![PopupOption::new(tr("管理 Agent", "Manage agents"))];
            rows.extend(menu.native.iter().map(|id| {
                PopupOption::new(format!(
                    "{} · {}",
                    id.display_name(),
                    tr("使用原生模型", "Use native model")
                ))
            }));
            root = root.child(
                options_popup("agent-actions", rows, menu.opened, Some(menu.index))
                    .at(menu.pos)
                    .on_select(cx.listener(move |s, i, w, cx| {
                        s.agent_action(k, *i, w, cx);
                        cx.notify();
                    }))
                    .on_dismiss(cx.listener(|s, _, _, cx| {
                        s.picker.agents_menu = None;
                        cx.notify();
                    })),
            );
        }
        if let Some((pos, i, opened)) = p.actions
            && let Some(r) = &p.focused
        {
            let default = self.startup.as_ref().is_some_and(|s| same_model(s, r));
            let marked = self.mark_for(r).is_some();
            let mut rows = vec![
                menu_option(
                    if default {
                        tr("取消默认", "Clear default")
                    } else {
                        tr("设置为默认", "Set as default")
                    },
                    Some("Shift+D"),
                    MenuMark::Plain,
                    w,
                    cx,
                ),
                PopupOption::new(if marked {
                    tr("修改标记", "Change mark")
                } else {
                    tr("设置标记", "Set mark")
                }),
            ];
            if marked {
                rows.push(PopupOption::new(tr("清除标记", "Clear mark")));
            }
            root = root.child(
                options_popup("model-actions", rows, opened, Some(i))
                    .at(pos)
                    .on_select(cx.listener(|s, i, _, cx| {
                        s.model_action(*i);
                        cx.notify();
                    }))
                    .on_dismiss(cx.listener(|s, _, _, cx| {
                        s.picker.actions = None;
                        cx.notify();
                    })),
            );
        }
        root
    }
}

fn note(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex_shrink_0()
        .text_size(type_size(12.))
        .text_color(rgb(color))
        .child(text.into())
}
