use super::*;
use e_native_ui::components::{
    action::{Variant, button_with},
    form::{Toggle, description, dialog, dialog_stroke},
    input::form_textarea,
};
use e_runtime::project_memory::{
    FACT_LIMIT, Fact, Operation, Preference, Request, TEXT_LIMIT, Target,
};
use yummy_gpui::kit::component::input::TextareaState;

pub(crate) fn label() -> &'static str {
    tr("项目记忆", "Project memory")
}

pub(crate) fn explanation() -> &'static str {
    tr(
        "普通会话可读取和保存同一项目的记忆，不同 Agent 和 Git 工作树共用。记忆保存在本地，使用时会发给模型。关闭不会删除记忆或影响 Bot，也无法撤回已发送的内容。",
        "Ordinary sessions can read and save memory across agents and Git worktrees in the same project. Memory is stored locally and sent to the model when used. Turning it off does not delete facts, affect Bots or retract anything already sent.",
    )
}

#[derive(Default)]
pub(crate) struct Setting {
    pub value: Option<bool>,
    pub pending: Option<(Instant, bool)>,
    pub error: Option<String>,
}

pub(crate) struct Sheet {
    target: Target,
    back_to_bot: bool,
    facts: Option<Vec<Fact>>,
    draft: Option<Draft>,
    pending: Option<(Instant, bool)>,
    dirty: bool,
    error: Option<String>,
}

struct Draft {
    id: Option<String>,
    text: Entity<TextareaState>,
    pinned: bool,
}

impl Desktop {
    pub(crate) fn memory_preference(&mut self, request: Preference) {
        if self.project_memory.pending.is_some() {
            return;
        }
        let token = Instant::now();
        self.project_memory.error = None;
        let reading = matches!(request, Preference::Read);
        if self.dispatch(Command::ProjectMemoryPreference(token, request)) {
            self.project_memory.pending = Some((token, reading));
        } else {
            self.project_memory.error =
                Some(tr("无法连接本地服务", "Local service unavailable").into());
        }
    }

    pub(crate) fn receive_memory_preference(
        &mut self,
        token: Instant,
        result: Result<bool, String>,
    ) {
        let Some((id, reading)) = self.project_memory.pending else {
            return;
        };
        if id != token {
            return;
        }
        self.project_memory.pending = None;
        match result {
            Ok(enabled) => {
                self.project_memory.value = Some(enabled);
                if let Some(setup) = &mut self.setup {
                    setup.seed_memory(enabled);
                }
            }
            Err(error) => {
                if reading {
                    self.project_memory.value = None;
                }
                self.project_memory.error = Some(error);
            }
        }
    }

    pub(in crate::ui) fn open_project_memory(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let back_to_bot = matches!(target, Target::Bot(_));
        self.memory_sheet = Some(Sheet {
            target,
            back_to_bot,
            facts: None,
            draft: None,
            pending: None,
            dirty: false,
            error: None,
        });
        self.popup(Menu::ProjectMemory, w, cx);
        self.request_memory(None);
    }

    pub(in crate::ui) fn close_project_memory(&mut self, w: &mut Window, cx: &mut Cx) {
        if self
            .memory_sheet
            .take()
            .is_some_and(|sheet| sheet.back_to_bot)
            && self.bot_ui.sheet.is_some()
        {
            self.popup(Menu::Bot, w, cx);
        } else {
            self.dismiss_menu(w, cx);
        }
    }

    fn request_memory(&mut self, operation: Option<Operation>) {
        let Some(sheet) = &self.memory_sheet else {
            return;
        };
        if sheet.pending.is_some() {
            return;
        }
        let token = Instant::now();
        let editing = operation.as_ref().is_some_and(Operation::is_edit);
        let sent = self.dispatch(Command::ProjectMemory(
            token,
            Request {
                target: sheet.target.clone(),
                operation,
            },
        ));
        let sheet = self.memory_sheet.as_mut().unwrap();
        if sent {
            sheet.pending = Some((token, editing));
            sheet.dirty = false;
            sheet.error = None;
        } else {
            sheet.error = Some(tr("无法连接本地服务", "Local service unavailable").into());
        }
    }

    pub(crate) fn invalidate_project_memory(&mut self) {
        if self.active_menu() == Some(Menu::Settings) {
            self.memory_preference(Preference::Read);
        }
        if let Some(sheet) = &mut self.memory_sheet {
            if sheet.pending.is_some() {
                sheet.dirty = true;
            } else {
                self.request_memory(None);
            }
        }
    }

    pub(crate) fn receive_project_memory(
        &mut self,
        token: Instant,
        result: Result<Vec<Fact>, String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(sheet) = &mut self.memory_sheet else {
            return;
        };
        let Some((id, editing)) = sheet.pending else {
            return;
        };
        if token != id {
            return;
        }
        sheet.pending = None;
        let mut refresh = sheet.dirty;
        match result {
            Ok(_) if editing => {
                sheet.draft = None;
                refresh = true;
                w.focus(&self.focus, cx);
            }
            Ok(facts) => sheet.facts = Some(facts),
            Err(error) => {
                sheet.error = Some(error);
                return;
            }
        }
        if refresh {
            self.request_memory(None);
        }
    }

    fn edit_memory(&mut self, fact: Option<Fact>, w: &mut Window, cx: &mut Cx) {
        let Some(sheet) = &mut self.memory_sheet else {
            return;
        };
        let text = cx.new(|cx| {
            let mut editor = TextareaState::new(w, cx).auto_grow(2, 6);
            if let Some(fact) = &fact {
                editor.set_value(fact.text.clone(), w, cx);
            }
            editor
        });
        cx.focus_view(&text, w);
        sheet.draft = Some(Draft {
            pinned: fact.as_ref().is_some_and(|f| f.pinned),
            id: fact.map(|f| f.id),
            text,
        });
        sheet.error = None;
    }

    fn save_memory(&mut self, cx: &mut Cx) {
        let Some(sheet) = &mut self.memory_sheet else {
            return;
        };
        let Some(draft) = &sheet.draft else {
            return;
        };
        let text = draft.text.read(cx).value().to_string();
        if text.trim().is_empty() || text.len() > TEXT_LIMIT {
            sheet.error = Some(
                tr(
                    "请输入非空且不超过 1024 UTF-8 字节的内容。",
                    "Enter a nonblank fact of up to 1024 UTF-8 bytes.",
                )
                .into(),
            );
            return;
        }
        let pinned = draft.pinned;
        let operation = match draft.id.clone() {
            Some(fact_id) => Operation::Update {
                fact_id,
                text,
                pinned,
            },
            None => Operation::Remember { text, pinned },
        };
        self.request_memory(Some(operation));
    }

    pub(super) fn project_memory_modal(&self, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(sheet) = &self.memory_sheet else {
            return div();
        };
        let loading = sheet.pending.is_some();
        let c = crate::theme::colors(cx);
        let mut content = column().gap(px(10.));
        if let Some(draft) = &sheet.draft {
            content = content
                .child(form_textarea(&draft.text, cx, |editor| {
                    editor
                        .disabled(sheet.pending.is_some_and(|(_, editing)| editing))
                        .aria_label(tr("记忆内容", "Fact text"))
                        .context_menu(menus::text_context(cx, draft.text.clone()))
                }))
                .child(
                    Toggle::new(
                        "project-memory-pin",
                        tr("置顶记忆", "Pin fact"),
                        draft.pinned,
                    )
                    .disabled(loading)
                    .on_toggle(
                        w,
                        cx,
                        click(cx, |s, _, _| {
                            if let Some(draft) = s
                                .memory_sheet
                                .as_mut()
                                .and_then(|sheet| sheet.draft.as_mut())
                            {
                                draft.pinned = !draft.pinned;
                            }
                        }),
                    ),
                )
                .child(
                    row()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            ghost_button(w, cx, "memory-cancel")
                                .child(tr("取消", "Cancel"))
                                .when(!loading, |b| {
                                    b.on_click(click(cx, |s, w, cx| {
                                        if let Some(sheet) = &mut s.memory_sheet {
                                            sheet.draft = None;
                                            sheet.error = None;
                                        }
                                        w.focus(&s.focus, cx);
                                    }))
                                }),
                        )
                        .child(
                            button_with(w, cx, "memory-save", Variant::Primary)
                                .child(if loading {
                                    tr("保存中…", "Saving…")
                                } else {
                                    tr("保存", "Save")
                                })
                                .when(!loading, |b| {
                                    b.on_click(click(cx, |s, _, cx| s.save_memory(cx)))
                                }),
                        ),
                );
        } else if let Some(facts) = &sheet.facts {
            content = content.child(
                row()
                    .justify_between()
                    .gap(px(8.))
                    .child(description(
                        if facts.is_empty() {
                            tr("还没有项目记忆", "No project memory yet").into()
                        } else {
                            format!("{} / {FACT_LIMIT}", facts.len())
                        },
                        cx,
                    ))
                    .child(
                        button(w, cx, "memory-add")
                            .child(glyph(Glyph::Plus, 14.))
                            .child(tr("添加记忆", "Add fact"))
                            .when(!loading, |b| {
                                b.on_click(click(cx, |s, w, cx| s.edit_memory(None, w, cx)))
                            }),
                    ),
            );
            for (index, fact) in facts.iter().enumerate() {
                let id = fact.id.clone();
                let draft = fact.clone();
                content = content.child(
                    row()
                        .gap(px(8.))
                        .flex_none()
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(rgb(c.border))
                        .when(fact.pinned, |r| {
                            r.child(glyph(Glyph::Asterisk, 13.).text_color(rgb(c.accent)))
                        })
                        .child(div().flex_1().min_w_0().child(fact.text.clone()))
                        .child(
                            tool(
                                w,
                                cx,
                                ("memory-edit", index),
                                Glyph::Pencil,
                                tr("编辑记忆", "Edit fact"),
                            )
                            .when(!loading, |b| {
                                b.on_click(click(cx, move |s, w, cx| {
                                    s.edit_memory(Some(draft.clone()), w, cx)
                                }))
                            }),
                        )
                        .child(
                            tool(
                                w,
                                cx,
                                ("memory-forget", index),
                                Glyph::Trash,
                                tr("忘记", "Forget"),
                            )
                            .when(!loading, |b| {
                                b.on_click(click(cx, move |s, _, _| {
                                    s.request_memory(Some(Operation::Forget {
                                        fact_id: id.clone(),
                                    }))
                                }))
                            }),
                        ),
                );
            }
        } else if loading {
            content = content.child(description(tr("正在读取…", "Loading…"), cx));
        } else {
            content = content.child(
                button(w, cx, "memory-retry")
                    .child(tr("重试", "Retry"))
                    .on_click(click(cx, |s, _, _| s.request_memory(None))),
            );
        }
        let size = client_bounds(w).size;
        let width = px(520.).min(size.width - px(24.)).max(px(1.));
        let height = px(570.)
            .min(size.height - self.key_hint_height(w) - px(24.))
            .max(px(1.));
        let project = match &sheet.target {
            Target::Workspace(path) => Some(path),
            Target::Bot(id) => self
                .bots
                .profiles
                .iter()
                .find(|profile| profile.id == *id)
                .map(|profile| &profile.root),
        };
        let (icon, close) = if sheet.back_to_bot {
            (Glyph::ArrowLeft, tr("返回", "Back"))
        } else {
            (Glyph::Close, tr("关闭", "Close"))
        };
        let header = row()
            .flex_none()
            .gap(px(8.))
            .justify_between()
            .child(div().text_size(type_size(18.)).child(label()))
            .child(
                tool(w, cx, "memory-close", icon, close)
                    .on_click(click(cx, Desktop::close_project_memory)),
            );
        let help = description(tr(
            "同一项目的工作树共用记忆。删除只移除这条记忆，不会更改聊天记录。",
            "Worktrees share these facts. Deleting a fact does not change conversation history.",
        ), cx).flex_none();
        let contents = column()
            .flex_1()
            .min_h_0()
            .p(px(20.))
            .gap(px(12.))
            .child(header)
            .when_some(project, |d, path| {
                d.child(description(path.display().to_string(), cx).truncate())
            })
            .child(help)
            .when_some(sheet.error.as_ref(), |d, e| {
                d.child(description(e.clone(), cx).text_color(rgb(c.error)))
            })
            .child(
                column()
                    .id("project-memory-scroll")
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content.flex_none()),
            );
        row()
            .absolute()
            .inset_0()
            .pb(self.key_hint_height(w))
            .justify_center()
            .child(
                dialog_backdrop(1., self.key_hint_height(w), w, cx)
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, w, cx| {
                            cx.stop_propagation();
                            s.close_project_memory(w, cx);
                        }),
                    ),
            )
            .child(
                dialog(width, height, 1., cx)
                    .h_auto()
                    .max_h(height)
                    .occlude()
                    .child(contents)
                    .child(dialog_stroke(cx)),
            )
    }
}
