mod prompts;

use super::*;
use e_native_ui::components::{
    action::{Variant, button_with},
    form::{Toggle, description, dialog, dialog_backdrop, dialog_stroke},
    input::{InputSurface, form_textarea},
};
use e_runtime::{
    BackendId,
    bot::{Choice, Fact, Request, Shape, Tone},
    shared_session::Route,
};
use yummy_gpui::kit::component::input::{InputEvent, InputState, TextareaState};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Profile,
    Appearance,
    Memory,
    Routes,
    AddRoute,
    Prompts,
}

struct RouteDraft {
    route: Route,
    enabled: bool,
    note: Entity<InputState>,
}

struct FactDraft {
    id: Option<String>,
    pinned: bool,
    text: Entity<TextareaState>,
}

pub(in crate::ui) struct Sheet {
    profile: Profile,
    name: Entity<InputState>,
    facts: Option<Vec<Fact>>,
    editing: Option<FactDraft>,
    prompts: prompts::Editor,
    original_routes: Vec<Choice>,
    routes: Vec<RouteDraft>,
    search: Entity<InputState>,
    page: Page,
    scroll: ScrollHandle,
}

fn input(text: String, w: &mut Window, cx: &mut Cx) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).default_value(text))
}

fn field(value: &Entity<InputState>, label: &'static str, cx: &Cx) -> InputSurface {
    text_input(value, label, InputSize::default(), cx, |input| {
        input.context_menu(menus::text_context(cx, value.clone()))
    })
}

pub(super) fn route_label(route: &Route) -> String {
    let agent = route.backend.display_name();
    let Some(model) = &route.model else {
        return agent.to_owned();
    };
    let mut label = format!("{agent} · {}/{}", model.provider, model.model);
    if let Some(level) = &model.reasoning_effort {
        label.push_str(&format!(" · {level}"));
    }
    label
}

impl Desktop {
    pub(in crate::ui) fn open_bot_profile(
        &mut self,
        k: Key,
        avatar_only: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(profile) = self.bot_profile(k).cloned() else {
            return;
        };
        if self.bot_ui.pending.is_some() {
            self.local_error(tr(
                "请等待 Bot 操作完成",
                "Wait for the current Bot operation.",
            ));
            return;
        }
        let id = profile.id.clone();
        let name = input(profile.name.clone(), w, cx);
        let search = input(String::new(), w, cx);
        cx.subscribe(&search, |_, _, e, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        self.bot_ui.sheet = Some(Sheet {
            profile,
            name,
            facts: None,
            editing: None,
            prompts: Default::default(),
            original_routes: Vec::new(),
            routes: Vec::new(),
            search,
            page: if avatar_only {
                Page::Appearance
            } else {
                Page::Profile
            },
            scroll: ScrollHandle::new(),
        });
        self.popup(Menu::Bot, w, cx);
        self.request_bot(Request::Get { id });
    }

    pub(crate) fn update_bot_sheet(
        &mut self,
        request: &Request,
        selected: Option<&str>,
        facts: Vec<Fact>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !matches!(self.menu, Some((Menu::Bot, _))) {
            return;
        }
        let Some(sheet) = &mut self.bot_ui.sheet else {
            return;
        };
        if matches!(request, Request::Routes { .. }) {
            sheet.original_routes.clone_from(&self.bots.routes);
            sheet.page = Page::Profile;
            sheet.scroll = ScrollHandle::new();
            w.focus(&self.focus, cx);
            return;
        }
        if selected != Some(&sheet.profile.id) {
            return;
        }
        match request {
            Request::Get { .. } => {
                if let Some(p) = self.bots.profiles.iter().find(|p| p.id == sheet.profile.id) {
                    sheet.profile = p.clone();
                    sheet
                        .name
                        .update(cx, |f, cx| f.set_value(p.name.clone(), w, cx));
                }
                sheet.original_routes.clone_from(&self.bots.routes);
                sheet.routes = self
                    .bots
                    .routes
                    .iter()
                    .map(|choice| RouteDraft {
                        route: choice.route.clone(),
                        enabled: choice.enabled,
                        note: input(choice.note.clone(), w, cx),
                    })
                    .collect();
                sheet.facts = Some(facts);
            }
            Request::Profile { .. } => self.dismiss_menu(w, cx),
            Request::Remember { .. } | Request::Update { .. } | Request::Forget { .. } => {
                sheet.facts = Some(facts);
                sheet.editing = None;
                w.focus(&self.focus, cx);
            }
            _ => {}
        }
    }

    fn bot_page(&mut self, page: Page, w: &mut Window, cx: &mut Cx) {
        if let Some(sheet) = &mut self.bot_ui.sheet {
            if sheet.page == Page::Prompts && sheet.prompts.back() {
                w.focus(&self.focus, cx);
                return;
            }
            sheet.page = page;
            sheet.scroll = ScrollHandle::new();
            if page == Page::AddRoute {
                sheet.search.update(cx, |field, cx| {
                    field.set_value("", w, cx);
                    field.focus(w, cx);
                });
            } else {
                w.focus(&self.focus, cx);
            }
            if page == Page::Prompts && sheet.prompts.needs_load() {
                self.load_bot_prompts(w, cx);
            }
        }
    }

    fn edit_fact(&mut self, fact: Option<&Fact>, w: &mut Window, cx: &mut Cx) {
        let Some(sheet) = &mut self.bot_ui.sheet else {
            return;
        };
        let text = cx.new(|cx| {
            let mut input = TextareaState::new(w, cx).auto_grow(2, 6);
            if let Some(f) = fact {
                input.set_value(f.text.clone(), w, cx);
            }
            input
        });
        cx.focus_view(&text, w);
        sheet.editing = Some(FactDraft {
            id: fact.map(|f| f.id.clone()),
            pinned: fact.is_some_and(|f| f.pinned),
            text,
        });
        sheet.scroll = ScrollHandle::new();
    }

    fn save_bot(&mut self, cx: &mut Cx) {
        let Some(sheet) = &self.bot_ui.sheet else {
            return;
        };
        let id = sheet.profile.id.clone();
        let request = match sheet.page {
            Page::Profile | Page::Appearance => {
                let name = sheet.name.read(cx).value().trim().to_owned();
                if name.is_empty() {
                    return self.local_error(tr("请输入 Bot 名称", "Enter a Bot name."));
                }
                Request::Profile {
                    id,
                    name,
                    shape: sheet.profile.shape,
                    tone: sheet.profile.tone,
                }
            }
            Page::Memory => {
                let Some(draft) = &sheet.editing else { return };
                let text = draft.text.read(cx).value().trim().to_owned();
                if text.is_empty() {
                    return self.local_error(tr("请输入记忆内容", "Enter a fact."));
                }
                let pinned = draft.pinned;
                if let Some(fact_id) = &draft.id {
                    Request::Update {
                        id,
                        fact: Fact {
                            id: fact_id.clone(),
                            text,
                            pinned,
                        },
                    }
                } else {
                    Request::Remember { id, text, pinned }
                }
            }
            Page::Routes if sheet.original_routes != self.bots.routes => {
                return self.local_error(tr(
                    "委派模型已在别处更改，请重新打开资料核对。",
                    "Assignment models changed elsewhere. Reopen the profile to review them.",
                ));
            }
            Page::Routes => Request::Routes {
                routes: sheet
                    .routes
                    .iter()
                    .map(|draft| Choice {
                        route: draft.route.clone(),
                        enabled: draft.enabled,
                        note: draft.note.read(cx).value().trim().to_owned(),
                    })
                    .collect(),
            },
            Page::AddRoute | Page::Prompts => return,
        };
        self.request_bot(request);
    }

    pub(in crate::ui) fn bot_modal(&self, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(sheet) = &self.bot_ui.sheet else {
            return div();
        };
        let page = sheet.page;
        let (title, help) = match page {
            Page::Profile => (
                tr("Bot 资料", "Bot profile"),
                tr(
                    "这个项目的所有工作树共用名称和头像。",
                    "All worktrees share this name and avatar.",
                ),
            ),
            Page::Appearance => (
                tr("更换头像", "Change avatar"),
                tr("选择造型和颜色。", "Choose a shape and color."),
            ),
            Page::Memory => (
                tr("项目记忆", "Project memory"),
                tr(
                    "同一项目的工作树共用记忆。忘记一条记忆不会删除聊天记录。",
                    "Worktrees share this memory. Forgetting a fact keeps the conversation history.",
                ),
            ),
            Page::Routes => (
                tr("Bot 委派模型", "Bot assignment models"),
                tr(
                    "所有项目共用。Bot 根据备注从已启用的模型中选择，不影响聊天模型。",
                    "All Bots choose among enabled models using your notes. This does not change the chat model.",
                ),
            ),
            Page::Prompts => (
                tr("Bot 提示词", "Bot prompts"),
                tr(
                    "下次发送普通消息时生效，不会中断当前任务。开关只影响提示词，不改变工具权限。",
                    "Changes apply on the next ordinary send without interrupting work. Switches affect guidance, not tool access.",
                ),
            ),
            Page::AddRoute => (
                tr("添加委派模型", "Add an assignment model"),
                tr(
                    "选择具体的 Pi 或 Codex 模型及可选的推理级别。",
                    "Choose an exact Pi or Codex model and optional reasoning effort.",
                ),
            ),
        };
        let compact = matches!(page, Page::Profile | Page::Appearance);
        let size = w.viewport_size();
        let width = px(if compact {
            396.
        } else if page == Page::Prompts {
            620.
        } else {
            520.
        })
        .min(size.width - px(24.))
        .max(px(1.));
        let height = px(if page == Page::Prompts { 680. } else { 570. })
            .min(size.height - self.key_hint_height(w) - px(24.))
            .max(px(1.));
        let mut header = row().flex_none().gap(px(8.));
        if !compact {
            let back = if page == Page::AddRoute {
                Page::Routes
            } else {
                Page::Profile
            };
            header = header.child(
                tool(w, cx, "bot-back", Glyph::ArrowLeft, tr("返回", "Back"))
                    .on_click(click(cx, move |s, w, cx| s.bot_page(back, w, cx))),
            );
        }
        header = header
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_size(type_size(18.))
                    .child(title),
            )
            .child(
                tool(w, cx, "bot-close", Glyph::Close, tr("关闭", "Close"))
                    .on_click(click(cx, |s, w, cx| s.dismiss_menu(w, cx))),
            );
        let loading = self.bot_ui.pending.is_some();
        let content = if sheet.facts.is_none() {
            column()
                .when(loading, |r| r.child(tr("正在读取…", "Loading…")))
                .when(!loading, |r| {
                    r.child(
                        button(w, cx, "bot-retry")
                            .child(tr("重试", "Retry"))
                            .on_click(click(cx, |s, _, _| {
                                if let Some(sheet) = &s.bot_ui.sheet {
                                    s.request_bot(Request::Get {
                                        id: sheet.profile.id.clone(),
                                    });
                                }
                            })),
                    )
                })
        } else {
            match page {
                Page::Profile | Page::Appearance => {
                    let mut content = sheet.appearance(w, cx);
                    if page == Page::Profile
                        && let Some(ids) = self.bot_ui.index.legacy.get(&sheet.profile.id)
                    {
                        let mut links = column().gap(px(4.));
                        let mut any = false;
                        for (i, target) in ids.iter().enumerate() {
                            let Some(key) = self.local_session(target) else {
                                continue;
                            };
                            any = true;
                            let target = target.clone();
                            links = links.child(
                                ghost_button(w, cx, ("legacy-session", i))
                                    .child(div().min_w_0().truncate().child(self.title(key)))
                                    .on_click(click(cx, move |s, w, cx| {
                                        s.dismiss_menu(w, cx);
                                        s.open_assignment(&target, w, cx);
                                    })),
                            );
                        }
                        if any {
                            content = content
                                .child(description(
                                    tr("早期委派的会话", "Earlier assigned sessions"),
                                    cx,
                                ))
                                .child(links);
                        }
                    }
                    content
                }
                Page::Prompts => sheet.prompts.panel(self.language, w, cx),
                Page::Memory => sheet.memory(w, cx),
                Page::Routes => sheet.routes(w, cx),
                Page::AddRoute => sheet.available(self, w, cx),
            }
        };
        let mut layout = column()
            .flex_1()
            .min_w_0()
            .max_h(height)
            .p(px(20.))
            .gap(px(14.))
            .text_size(type_size(13.))
            .child(header)
            .when(page != Page::Appearance, |r| {
                r.child(description(help, cx).flex_none())
            });
        if page == Page::AddRoute {
            layout = layout.child(field(
                &sheet.search,
                tr("搜索模型或推理级别", "Search models or efforts"),
                cx,
            ));
        }
        layout = if page == Page::Prompts {
            layout.child(content)
        } else {
            layout.child(
                column()
                    .id("bot-scroll")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&sheet.scroll)
                    .child(content.flex_none()),
            )
        };
        if sheet.facts.is_some()
            && (compact
                || page == Page::Routes
                || (page == Page::Memory && sheet.editing.is_some()))
        {
            layout = layout.child(
                row()
                    .flex_none()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        ghost_button(w, cx, "bot-cancel")
                            .child(tr("取消", "Cancel"))
                            .on_click(click(cx, move |s, w, cx| {
                                if page == Page::Memory {
                                    if let Some(sheet) = &mut s.bot_ui.sheet {
                                        sheet.editing = None;
                                    }
                                    w.focus(&s.focus, cx);
                                } else {
                                    s.dismiss_menu(w, cx);
                                }
                            })),
                    )
                    .child(
                        button_with(w, cx, "bot-save", Variant::Primary)
                            .child(if loading {
                                tr("保存中…", "Saving…")
                            } else {
                                tr("保存", "Save")
                            })
                            .when(!loading, |b| {
                                b.on_click(click(cx, |s, _, cx| s.save_bot(cx)))
                            }),
                    ),
            );
        }
        row()
            .absolute()
            .inset_0()
            .pb(self.key_hint_height(w))
            .justify_center()
            .child(
                dialog_backdrop(1.)
                    .bottom(self.key_hint_height(w))
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, w, cx| {
                            cx.stop_propagation();
                            s.dismiss_menu(w, cx);
                        }),
                    ),
            )
            .child(
                dialog(width, height, 1., cx)
                    .h_auto()
                    .max_h(height)
                    .occlude()
                    .child(layout)
                    .child(dialog_stroke(cx)),
            )
    }
}

impl Sheet {
    fn appearance(&self, w: &mut Window, cx: &mut Cx) -> Div {
        let c = e_native_ui::theme::palette(e_native_ui::theme::Preset::Ferra, cx);
        let preview = avatar(&self.profile, Mood::Idle, 54., w, cx);
        let mut body = column()
            .items_center()
            .gap(px(14.))
            .py(px(4.))
            .child(preview);
        if self.page == Page::Profile {
            body = body.child(div().w_full().max_w(px(280.)).child(field(
                &self.name,
                tr("Bot 名称", "Bot name"),
                cx,
            )));
        }
        let mut shapes = row().max_w_full().flex_wrap().justify_center().gap(px(5.));
        for (i, shape) in Shape::ALL.into_iter().enumerate() {
            let mut profile = self.profile.clone();
            profile.shape = shape;
            let face = avatar(&profile, Mood::Idle, 34., w, cx);
            shapes = shapes.child(
                ghost_button(w, cx, ("bot-shape", i))
                    .py(px(7.))
                    .rounded(px(crate::theme::radius(cx).md.into()))
                    .when(self.profile.shape == shape, |r| {
                        r.bg(rgb(crate::theme::colors(cx).active))
                    })
                    .child(face)
                    .tooltip(tooltip(format!("{shape:?}")))
                    .on_click(click(cx, move |s, _, _| {
                        if let Some(sheet) = &mut s.bot_ui.sheet {
                            sheet.profile.shape = shape;
                        }
                    })),
            );
        }
        let mut colors = row().max_w_full().flex_wrap().justify_center().gap(px(10.));
        for (i, tone) in Tone::ALL.into_iter().enumerate() {
            let color = match tone {
                Tone::Accent => c.accent,
                Tone::Rose => c.rose,
                Tone::Success => c.success,
                Tone::Warning => c.warning,
                Tone::Error => c.error,
                Tone::Link => c.link_hover,
                Tone::Mist => c.mist,
                Tone::Text => c.text,
            };
            colors = colors.child(
                row()
                    .id(("bot-tone", i))
                    .size(px(25.))
                    .rounded_full()
                    .bg(rgb(color))
                    .cursor_pointer()
                    .justify_center()
                    .tooltip(tooltip(format!("{tone:?}")))
                    .when(self.profile.tone == tone, |r| {
                        r.child(glyph(Glyph::Check, 14.).text_color(rgb(c.background)))
                    })
                    .on_click(click(cx, move |s, _, _| {
                        if let Some(sheet) = &mut s.bot_ui.sheet {
                            sheet.profile.tone = tone;
                        }
                    })),
            );
        }
        body.child(shapes)
            .child(colors)
            .when(self.page == Page::Profile, |body| {
                let colors = crate::theme::colors(cx);
                let mut options = column()
                    .w_full()
                    .mt(px(4.))
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(rgb(colors.border));
                let facts = self.facts.as_ref().map_or(0, Vec::len);
                let enabled = self.routes.iter().filter(|r| r.enabled).count();
                for (id, icon, label, detail, page) in [
                    (
                        "bot-memory",
                        Glyph::BookOpen,
                        tr("项目记忆", "Project memory"),
                        facts.to_string(),
                        Page::Memory,
                    ),
                    (
                        "bot-routes",
                        Glyph::Cpu,
                        tr("委派模型", "Assignment models"),
                        format!("{} · {enabled}", tr("全局", "Global")),
                        Page::Routes,
                    ),
                    (
                        "bot-prompts",
                        Glyph::FileText,
                        tr("提示词", "Prompts"),
                        tr("全局与当前 Bot", "Global and this Bot").into(),
                        Page::Prompts,
                    ),
                ] {
                    options = options.child(
                        ghost_button(w, cx, id)
                            .min_h(px(36.))
                            .gap(px(9.))
                            .child(glyph(icon, 16.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(rgb(colors.text))
                                    .child(label),
                            )
                            .child(div().text_size(type_size(12.)).child(detail))
                            .child(glyph(Glyph::ChevronRight, 14.))
                            .on_click(click(cx, move |s, w, cx| s.bot_page(page, w, cx))),
                    );
                }
                body.child(options)
            })
    }

    fn memory(&self, w: &mut Window, cx: &mut Cx) -> Div {
        if let Some(edit) = &self.editing {
            return column()
                .gap(px(10.))
                .child(form_textarea(&edit.text, cx, |editor| {
                    editor.context_menu(menus::text_context(cx, edit.text.clone()))
                }))
                .child(
                    Toggle::new("bot-pin", tr("置顶记忆", "Pin memory"), edit.pinned).on_toggle(
                        w,
                        cx,
                        click(cx, |s, _, _| {
                            if let Some(edit) = s
                                .bot_ui
                                .sheet
                                .as_mut()
                                .and_then(|sheet| sheet.editing.as_mut())
                            {
                                edit.pinned = !edit.pinned;
                            }
                        }),
                    ),
                );
        }
        let facts = self.facts.as_deref().unwrap_or_default();
        let total = if facts.is_empty() {
            tr("还没有项目记忆", "No project memory yet").to_owned()
        } else {
            format!("{} · {}", tr("已保存", "Saved"), facts.len())
        };
        let mut body = column().gap(px(8.)).child(
            row()
                .justify_between()
                .flex_wrap()
                .gap(px(8.))
                .child(description(total, cx))
                .child(
                    button(w, cx, "bot-add-memory")
                        .child(glyph(Glyph::Plus, 14.))
                        .child(tr("添加记忆", "Add memory"))
                        .on_click(click(cx, |s, w, cx| s.edit_fact(None, w, cx))),
                ),
        );
        for (i, fact) in facts.iter().enumerate() {
            let draft = fact.clone();
            let fact_id = fact.id.clone();
            let id = self.profile.id.clone();
            body = body.child(
                row()
                    .gap(px(6.))
                    .flex_none()
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(rgb(crate::theme::colors(cx).border))
                    .when(fact.pinned, |r| {
                        r.child(
                            glyph(Glyph::Asterisk, 13.)
                                .text_color(rgb(crate::theme::colors(cx).accent)),
                        )
                    })
                    .child(div().flex_1().min_w_0().child(fact.text.clone()))
                    .child(
                        tool(
                            w,
                            cx,
                            ("bot-edit-memory", i),
                            Glyph::Pencil,
                            tr("编辑记忆", "Edit memory"),
                        )
                        .on_click(click(cx, move |s, w, cx| s.edit_fact(Some(&draft), w, cx))),
                    )
                    .child(
                        tool(w, cx, ("bot-forget", i), Glyph::Trash, tr("忘记", "Forget"))
                            .on_click(click(cx, move |s, _, _| {
                                s.request_bot(Request::Forget {
                                    id: id.clone(),
                                    fact_id: fact_id.clone(),
                                })
                            })),
                    ),
            );
        }
        body
    }

    fn routes(&self, w: &mut Window, cx: &mut Cx) -> Div {
        let enabled = self.routes.iter().filter(|draft| draft.enabled).count();
        let status = if enabled == 0 {
            tr(
                "未启用模型，Bot 无法派发任务。",
                "No models enabled. Bots cannot assign tasks.",
            )
            .to_owned()
        } else {
            format!(
                "{} · {enabled} / {}",
                tr("已启用", "Enabled"),
                self.routes.len()
            )
        };
        let mut body = column().gap(px(12.)).child(
            row()
                .justify_between()
                .flex_wrap()
                .gap(px(8.))
                .child(description(status, cx).when(enabled == 0, |r| {
                    r.text_color(rgb(crate::theme::colors(cx).warning))
                }))
                .child(
                    button(w, cx, "bot-add-route")
                        .child(glyph(Glyph::Plus, 14.))
                        .child(tr("添加模型", "Add model"))
                        .on_click(click(cx, |s, w, cx| s.bot_page(Page::AddRoute, w, cx))),
                ),
        );
        for (i, draft) in self.routes.iter().enumerate() {
            let label = route_label(&draft.route);
            body = body.child(
                column()
                    .flex_none()
                    .gap(px(4.))
                    .border_t_1()
                    .border_color(rgb(crate::theme::colors(cx).border))
                    .pt(px(8.))
                    .child(
                        row()
                            .gap(px(4.))
                            .child(
                                Toggle::new(("bot-enabled", i), label.clone(), draft.enabled)
                                    .content(
                                        row()
                                            .gap(px(8.))
                                            .child(
                                                agent_mark(draft.route.backend)
                                                    .size(px(16.))
                                                    .text_color(rgb(
                                                        crate::theme::colors(cx).text_secondary
                                                    )),
                                            )
                                            .child(div().flex_1().truncate().child(label.clone())),
                                    )
                                    .on_toggle(
                                        w,
                                        cx,
                                        click(cx, move |s, _, _| {
                                            if let Some(item) = s
                                                .bot_ui
                                                .sheet
                                                .as_mut()
                                                .and_then(|sheet| sheet.routes.get_mut(i))
                                            {
                                                item.enabled = !item.enabled;
                                            }
                                        }),
                                    )
                                    .flex_1()
                                    .min_w_0()
                                    .tooltip(tooltip(label)),
                            )
                            .child(
                                tool(
                                    w,
                                    cx,
                                    ("bot-remove-route", i),
                                    Glyph::Trash,
                                    tr("移除模型", "Remove model"),
                                )
                                .on_click(click(
                                    cx,
                                    move |s, _, _| {
                                        if let Some(sheet) = &mut s.bot_ui.sheet
                                            && i < sheet.routes.len()
                                        {
                                            sheet.routes.remove(i);
                                        }
                                    },
                                )),
                            ),
                    )
                    .child(field(
                        &draft.note,
                        tr(
                            "备注，例如：适合排查复杂问题",
                            "Note, e.g. good for complex debugging",
                        ),
                        cx,
                    )),
            );
        }
        body
    }

    fn available(&self, desktop: &Desktop, w: &mut Window, cx: &mut Cx) -> Div {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut body = column().gap(px(4.));
        let mut count = 0usize;
        for route in &desktop.models {
            if !matches!(route.backend, BackendId::Pi | BackendId::Codex) || route.model.is_none() {
                continue;
            }
            let efforts = desktop
                .efforts
                .iter()
                .find(|(r, _)| crate::port::same_model(route, r))
                .into_iter()
                .flat_map(|(_, values)| values.iter().cloned().map(Some));
            for effort in std::iter::once(None).chain(efforts) {
                let mut option = route.clone();
                option.model.as_mut().unwrap().reasoning_effort = effort;
                let label = route_label(&option);
                if !label.to_lowercase().contains(&query)
                    || self.routes.iter().any(|draft| draft.route == option)
                {
                    continue;
                }
                if count == 48 {
                    return body.child(description(
                        tr("输入更多字符以缩小范围。", "Type more to narrow results."),
                        cx,
                    ));
                }
                body = body.child(
                    ghost_button(w, cx, ("bot-route", count))
                        .justify_start()
                        .gap(px(8.))
                        .child(
                            agent_mark(route.backend)
                                .text_color(rgb(crate::theme::colors(cx).text_secondary))
                                .size(px(15.)),
                        )
                        .child(div().flex_1().truncate().child(label.clone()))
                        .tooltip(tooltip(label))
                        .on_click(click(cx, move |s, w, cx| {
                            if let Some(sheet) = &mut s.bot_ui.sheet {
                                sheet.routes.insert(
                                    0,
                                    RouteDraft {
                                        route: option.clone(),
                                        enabled: true,
                                        note: input(String::new(), w, cx),
                                    },
                                );
                                s.bot_page(Page::Routes, w, cx);
                            }
                        })),
                );
                count += 1;
            }
        }
        if count == 0 {
            body = body.child(description(
                tr(
                    "没有匹配的模型。请检查已启用的 Agent 和模型列表。",
                    "No matching model. Check enabled agents and the model catalog.",
                ),
                cx,
            ));
        }
        body
    }
}
