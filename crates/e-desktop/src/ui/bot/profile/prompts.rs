use super::*;
use crate::i18n::Language;
use e_native_ui::components::input::form_textarea;
use e_native_ui::components::{
    action::disabled_button,
    form::{Segments, section},
};
use e_runtime::bot::prompts::{
    Action, Edit, Group, Layer, Module, Override, Page as Catalog, Request as Query, Settings,
};
use yummy_gpui::kit::component::input::TextareaState;

#[derive(Default)]
pub(super) struct Editor {
    saved: Option<Catalog>,
    draft: Settings,
    global: bool,
    view: View,
    job: Option<Task<()>>,
    error: Option<String>,
    scroll: ScrollHandle,
}

#[derive(Default)]
enum View {
    #[default]
    List,
    Module(usize, Option<Entity<TextareaState>>),
    Preview(String),
}

impl Desktop {
    pub(super) fn load_bot_prompts(&mut self, w: &mut Window, cx: &mut Cx) {
        self.query_prompts(Action::Load, w, cx);
    }

    fn query_prompts(&mut self, action: Action, w: &mut Window, cx: &mut Cx) {
        let Some(sheet) = &mut self.bot_ui.sheet else {
            return;
        };
        if sheet.prompts.job.is_some() {
            return;
        }
        sheet.prompts.error = None;
        let preview = matches!(action, Action::Preview(_));
        let request = Query {
            id: sheet.profile.id.clone(),
            action,
        };
        let (reply, done) = tokio::sync::oneshot::channel();
        if !self.dispatch(Command::BotPrompts(request, reply)) {
            return;
        }
        // The sheet owns the receiver: closing it retires the reply, not the submitted edit.
        let job = cx.spawn_in(w, async move |view, cx| {
            let result = done.await.unwrap_or_else(|_| {
                Err(tr("提示词请求未完成", "Bot prompt request did not complete.").into())
            });
            let _ = view.update_in(cx, |s, _, cx| {
                let Some(sheet) = &mut s.bot_ui.sheet else {
                    return;
                };
                let editor = &mut sheet.prompts;
                editor.job = None;
                match result {
                    Ok(page) if preview => editor.open(View::Preview(page.preview)),
                    Ok(page) => {
                        editor.draft.clone_from(&page.settings);
                        editor.saved = Some(page);
                    }
                    Err(error) => editor.error = Some(error),
                }
                cx.notify();
            });
        });
        self.bot_ui.sheet.as_mut().unwrap().prompts.job = Some(job);
    }

    fn prompt_editor(&mut self) -> &mut Editor {
        &mut self
            .bot_ui
            .sheet
            .as_mut()
            .expect("open Bot profile")
            .prompts
    }
}

impl Editor {
    pub(super) fn needs_load(&self) -> bool {
        self.saved.is_none() && self.job.is_none()
    }

    fn open(&mut self, view: View) {
        self.view = view;
        self.scroll = ScrollHandle::new();
        self.error = None;
    }

    pub(super) fn back(&mut self) -> bool {
        if self.job.is_some() {
            return true;
        }
        if matches!(self.view, View::List) {
            return false;
        }
        self.open(View::List);
        true
    }

    fn layer(&mut self) -> &mut Layer {
        if self.global {
            &mut self.draft.global
        } else {
            &mut self.draft.local
        }
    }

    fn value(&self, id: &str) -> Option<&Override> {
        if self.global {
            self.draft.global.get(id)
        } else {
            self.draft.effective(id)
        }
    }

    fn edit(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let module = &self.saved.as_ref().unwrap().modules[index];
        let area = (module.group != Group::Fixed).then(|| {
            let text = self
                .value(&module.id)
                .and_then(|v| v.text.as_ref())
                .unwrap_or(&module.builtin)
                .clone();
            cx.new(|cx| {
                let mut input = TextareaState::new(w, cx).auto_grow(6, 14);
                input.set_value(text, w, cx);
                input
            })
        });
        self.open(View::Module(index, area));
    }

    fn apply(&mut self, cx: &Cx) {
        let View::Module(index, Some(area)) = &self.view else {
            return;
        };
        let module = &self.saved.as_ref().unwrap().modules[*index];
        let id = module.id.clone();
        let text = area.read(cx).value().to_string();
        if text.trim().is_empty() && module.group != Group::Custom {
            self.error = Some(
                tr(
                    "请输入提示词，或选择恢复默认。",
                    "Enter prompt text or restore the default.",
                )
                .into(),
            );
            return;
        }
        let limit = e_runtime::bot::prompts::MAX_MODULE_BYTES;
        if text.len() > limit || text.contains('\0') {
            self.error = Some(format!(
                "{} {limit} {}",
                tr("每段最多", "Maximum:"),
                tr(
                    "个 UTF-8 字节，且不能包含空字符。",
                    "UTF-8 bytes per module without NUL."
                )
            ));
            return;
        }
        let custom = !text.trim().is_empty() && text != module.builtin;
        if !custom && self.global {
            self.layer().remove(&id);
        } else {
            self.layer().insert(
                id,
                Override {
                    enabled: true,
                    text: custom.then_some(text),
                },
            );
        }
        self.open(View::List);
    }

    fn toggle(&mut self, id: String) {
        let mut value = self.value(&id).cloned().unwrap_or(Override {
            enabled: true,
            text: None,
        });
        value.enabled = !value.enabled;
        let inherited = (!self.global).then(|| self.draft.global.get(&id)).flatten();
        if inherited.map_or(value.enabled && value.text.is_none(), |v| v == &value) {
            self.layer().remove(&id);
        } else {
            self.layer().insert(id, value);
        }
        self.error = None;
    }

    pub(super) fn panel(&self, language: Language, w: &mut Window, cx: &mut Cx) -> Div {
        let mut panel = column().min_h_0().gap(px(12.));
        if let Some(error) = &self.error {
            panel = panel.child(
                description(error.clone(), cx)
                    .flex_none()
                    .text_color(rgb(crate::theme::colors(cx).error)),
            );
        }
        if self.job.is_some() {
            return panel.child(description(tr("处理中…", "Working…"), cx));
        }
        let Some(page) = &self.saved else {
            return panel.child(
                button(w, cx, "prompt-retry")
                    .child(tr("重试", "Retry"))
                    .on_click(click(cx, |s, w, cx| s.load_bot_prompts(w, cx))),
            );
        };
        let scroll = column()
            .min_h_0()
            .id("bot-prompt-scroll")
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        match &self.view {
            View::Preview(text) => panel
                .child(section(
                    tr("完整 Bot 行为提示词", "Full Bot behavior prompt"),
                    cx,
                ))
                .child(scroll.child(div().flex_none().w_full().child(text.clone()))),
            View::Module(index, area) => {
                let module = &page.modules[*index];
                panel = panel.child(section(title(module, language), cx));
                let Some(area) = area else {
                    return panel
                        .child(scroll.child(div().flex_none().child(module.builtin.clone())));
                };
                let id = module.id.clone();
                let mut actions = row().flex_none().flex_wrap().gap(px(8.));
                if !self.global {
                    let key = id.clone();
                    actions = actions.child(
                        button(w, cx, "prompt-inherit")
                            .child(tr("跟随全局", "Use global"))
                            .on_click(click(cx, move |s, w, cx| {
                                let editor = s.prompt_editor();
                                editor.layer().remove(&key);
                                editor.open(View::List);
                                w.focus(&s.focus, cx);
                            })),
                    );
                }
                let actions = actions
                    .child(
                        button(w, cx, "prompt-default")
                            .child(tr("恢复内置", "Use built-in"))
                            .on_click(click(cx, move |s, w, cx| {
                                let editor = s.prompt_editor();
                                if editor.global {
                                    editor.layer().remove(&id);
                                } else {
                                    editor.layer().insert(
                                        id.clone(),
                                        Override {
                                            enabled: true,
                                            text: None,
                                        },
                                    );
                                }
                                editor.open(View::List);
                                w.focus(&s.focus, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        button_with(w, cx, "prompt-apply", Variant::Primary)
                            .child(tr("应用到草稿", "Apply to draft"))
                            .on_click(click(cx, |s, w, cx| {
                                s.prompt_editor().apply(cx);
                                w.focus(&s.focus, cx);
                            })),
                    );
                panel
                    .child(scroll.child(form_textarea(area, cx, |editor| {
                        editor.context_menu(menus::text_context(cx, area.clone()))
                    })))
                    .child(actions)
            }
            View::List => {
                let segments = Segments::new("bot-prompt-scope", usize::from(self.global), w);
                let mut scope = segments.container(cx);
                for (i, label) in [tr("当前 Bot", "This Bot"), tr("所有 Bot", "All Bots")]
                    .into_iter()
                    .enumerate()
                {
                    scope = scope.child(segments.item(i, ("bot-scope", i), label, cx).on_click(
                        click(cx, move |s, _, _| {
                            let editor = s.prompt_editor();
                            editor.global = i == 1;
                            editor.open(View::List);
                        }),
                    ));
                }
                panel
                    .child(scope)
                    .child(scroll.child(self.list(page, language, w, cx)))
                    .child(self.footer(page, w, cx))
            }
        }
    }

    fn list(&self, page: &Catalog, language: Language, w: &mut Window, cx: &mut Cx) -> Div {
        let mut list = column().flex_none().gap(px(4.));
        let mut previous = None;
        for (i, module) in page.modules.iter().enumerate() {
            if previous != Some(module.group) {
                previous = Some(module.group);
                let label = match module.group {
                    Group::Fixed => tr("固定规则", "Fixed rules"),
                    Group::Behavior => tr("基础行为", "Behavior"),
                    Group::Assignments => tr("代理管理", "Assignments"),
                    Group::Custom => tr("自定义", "Custom"),
                };
                list = list.child(section(label, cx).mt(px(4.)));
            }
            let label = title(module, language);
            let edit = click(cx, move |s, w, cx| s.prompt_editor().edit(i, w, cx));
            if module.group == Group::Fixed {
                list = list.child(
                    ghost_button(w, cx, ("prompt-fixed", i))
                        .justify_between()
                        .child(label)
                        .child(glyph(Glyph::ChevronRight, 14.))
                        .on_click(edit),
                );
                continue;
            }
            let id = module.id.clone();
            let value = self.value(&id);
            let empty = module.builtin.is_empty() && value.is_none_or(|v| v.text.is_none());
            let checked = !empty && value.is_none_or(|v| v.enabled);
            let source = if !self.global && !self.draft.local.contains_key(&id) {
                tr("跟随全局", "Global")
            } else if value.is_some_and(|v| v.text.is_some()) {
                tr("自定义", "Custom")
            } else if empty {
                tr("空", "Empty")
            } else {
                tr("内置", "Built-in")
            };
            let toggle = Toggle::new(("module", i), label.clone(), checked)
                .content(
                    row()
                        .gap(px(6.))
                        .child(div().min_w_0().truncate().flex_1().child(label))
                        .child(description(source, cx).flex_none().mr(px(8.))),
                )
                .on_toggle(
                    w,
                    cx,
                    click(cx, move |s, w, cx| {
                        let editor = s.prompt_editor();
                        if empty {
                            editor.edit(i, w, cx);
                        } else {
                            editor.toggle(id.clone());
                        }
                    }),
                );
            list = list.child(
                row()
                    .flex_none()
                    .gap(px(6.))
                    .child(toggle.flex_1().min_w_0())
                    .child(
                        tool(
                            w,
                            cx,
                            ("prompt-edit", i),
                            Glyph::Pencil,
                            tr("查看及编辑", "View and edit"),
                        )
                        .on_click(edit),
                    ),
            );
        }
        list
    }

    fn footer(&self, page: &Catalog, w: &mut Window, cx: &mut Cx) -> Div {
        let save = if self.draft == page.settings {
            disabled_button(cx, tr("保存", "Save")).into_any_element()
        } else {
            button_with(w, cx, "prompts-save-all", Variant::Primary)
                .child(tr("保存更改", "Save changes"))
                .on_click(click(cx, |s, w, cx| {
                    let editor = s.prompt_editor();
                    let edit = Edit {
                        before: editor.saved.as_ref().unwrap().settings.clone(),
                        after: editor.draft.clone(),
                    };
                    s.query_prompts(Action::Save(edit), w, cx);
                }))
                .into_any_element()
        };
        row()
            .flex_none()
            .flex_wrap()
            .gap(px(8.))
            .child(
                button(w, cx, "prompt-reset-scope")
                    .child(if self.global {
                        tr("恢复全局默认", "Reset global defaults")
                    } else {
                        tr("全部跟随全局", "Inherit all")
                    })
                    .on_click(click(cx, |s, _, _| s.prompt_editor().layer().clear())),
            )
            .child(div().flex_1())
            .child(
                button(w, cx, "prompt-preview")
                    .child(tr("预览当前 Bot", "Preview this Bot"))
                    .on_click(click(cx, |s, w, cx| {
                        let draft = s.prompt_editor().draft.clone();
                        s.query_prompts(Action::Preview(draft), w, cx);
                    })),
            )
            .child(save)
    }
}

fn title(module: &Module, language: Language) -> String {
    if language == Language::English {
        return module.title.clone();
    }
    let tr = |zh, en| language.text(zh, en);
    match module.id.as_str() {
        "identity" => tr("身份与操作规则", "Identity and operating rules"),
        "communication" => tr("沟通风格", "Communication style"),
        "clarification" => tr("需求澄清", "Clarification"),
        "research" => tr("主动调研", "Research"),
        "history" => tr("历史查询", "History lookup"),
        "memory" => tr("记忆管理", "Memory management"),
        "delegation" => tr("任务执行与委派", "Task execution and delegation"),
        "continuity" => tr("会话复用", "Conversation reuse"),
        "model_selection" => tr("模型调度", "Model selection"),
        "parallelism" => tr("并行调度", "Parallel scheduling"),
        "quality" => tr("质量管理", "Quality management"),
        "acceptance" => tr("独立验收", "Independent acceptance"),
        "coordination" => tr("静默协调", "Silent coordination"),
        "custom" => tr("自定义指令", "Custom instructions"),
        _ => &module.title,
    }
    .into()
}
