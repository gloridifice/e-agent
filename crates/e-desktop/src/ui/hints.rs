use super::*;
use crate::i18n::action_name;
use e_frontend::key_mapping::{Action as KeyAction, Scope};
use e_native_ui::components::shortcut::{Hint, hint_strip};

#[derive(Default)]
pub(super) struct Hints {
    pub(super) name: &'static str,
    local: Vec<Hint>,
    global: Vec<Hint>,
}

impl Hints {
    pub(super) fn key(&mut self, label: impl Into<String>, text: &'static str) {
        let label = label.into();
        if !label.is_empty() && label != "—" {
            self.local.push((label, text.into()));
        }
    }
    pub(super) fn close(&mut self) {
        self.key("Esc", tr("关闭", "Close"));
    }
    pub(super) fn cancel(&mut self) {
        self.key("Esc", tr("取消", "Cancel"));
    }
    pub(super) fn menu(&mut self, name: &'static str) {
        self.name = name;
        self.key("↑↓", tr("选择", "Select"));
        self.key("Enter", tr("确认", "Confirm"));
        self.close();
    }
}

impl Desktop {
    pub(super) fn key_hint_height(&self, w: &Window) -> Pixels {
        if self.show_key_hints {
            w.rem_size() * 1.5
        } else {
            px(0.)
        }
    }

    pub(super) fn key_hints(&self, height: Pixels, w: &mut Window, cx: &mut Cx) -> Div {
        let mut hints = Hints::default();
        self.collect_hints(&mut hints, w, cx);
        hint_strip(
            hints.name,
            hints.local,
            hints.global,
            height,
            crate::ui::client_bounds(w).size.width,
            w,
            cx,
        )
        .absolute()
        .bottom(px(WORKSPACE_INSET * 0.5))
        .left_0()
        .right_0()
    }

    fn menu_hints(&self, menu: Menu, h: &mut Hints, w: &Window) {
        match menu {
            Menu::Setup => h.name = tr("初始设置", "Initial setup"),
            Menu::Bot => {
                if let Some(models) = self.bot_picking() {
                    h.name = tr("委派模型", "Assignment model");
                    h.key("↑↓", tr("选择", "Select"));
                    if models {
                        h.key("Tab", tr("思考强度", "Effort"));
                        h.key("Alt+←", tr("返回", "Back"));
                    }
                    h.key("Enter", tr("确认", "Confirm"));
                    h.key("Esc", tr("取消", "Cancel"));
                } else {
                    h.name = tr("Bot 资料", "Bot profile");
                    h.close();
                }
            }
            Menu::Settings if self.shortcuts.capture.is_some() => {
                h.name = tr("按下组合键录入快捷键", "Press a key combination to record");
            }
            Menu::Settings if self.shortcut_menu.is_none() => {
                h.name = tr("设置", "Settings");
                if self.focus.is_focused(w) {
                    h.key("↑↓", tr("切换页面", "Switch page"));
                }
                h.close();
            }
            Menu::Models(_) | Menu::Effort(_) => self.picker_hints(menu, w, h),
            Menu::Rename(_) => {
                h.name = tr("重命名", "Rename");
                h.key("Enter", tr("保存", "Save"));
                h.cancel();
            }
            Menu::History(kind) => {
                h.name = kind.title();
                if self.history_confirming() {
                    h.cancel();
                } else {
                    h.close();
                }
            }
            Menu::Help => {
                h.name = tr("帮助", "Help");
                h.close();
            }
            Menu::ConfirmChatPanels(..)
            | Menu::ConfirmDelete(_)
            | Menu::ConfirmTerminal(_)
            | Menu::ConfirmText(..)
            | Menu::ConfirmWithdrawal(..)
            | Menu::ConfirmForceEnd(..) => h.menu(tr("确认操作", "Confirmation")),
            _ => h.menu(tr("菜单", "Menu")),
        }
    }

    fn collect_hints(&self, h: &mut Hints, w: &mut Window, cx: &mut Cx) {
        use KeyAction::*;
        let key = |a| self.shortcuts.hint(a);
        if self.viewer.is_some() && self.context_menu.is_none() {
            h.name = tr("图片预览", "Image preview");
            h.close();
            return;
        }
        if let Some(menu) = self.active_menu() {
            self.menu_hints(menu, h, w);
            return;
        }
        if self.drag.is_some() {
            h.cancel();
            return;
        }
        if let Some(nav) = &self.navigation {
            let (prev, next) = match nav.track {
                Track::Sidebar => {
                    h.name = tr("切换会话", "Conversations");
                    (PreviousSession, NextSession)
                }
                Track::Tabs(_) => {
                    h.name = tr("切换标签", "Tabs");
                    (PreviousTab, NextTab)
                }
            };
            h.key(key(prev), tr("上一个", "Previous"));
            h.key(key(next), tr("下一个", "Next"));
            h.cancel();
            return;
        }
        if self.voice.active(self.current) {
            h.name = tr("语音输入", "Dictation");
            if self.voice.recording(self.current) {
                h.key(key(ToggleVoice), tr("结束录音", "Finish recording"));
            }
            h.cancel();
            return;
        }
        if let Some((name, action)) = self.completion_hint(w, cx) {
            h.name = name;
            if let Some(action) = action {
                h.key("↑↓", tr("选择", "Select"));
                if action == completion::Accept::Execute {
                    h.key("Enter", tr("执行", "Run"));
                    h.key("Tab", tr("补全", "Complete"));
                } else {
                    h.key("Tab / Enter", tr("补全", "Complete"));
                }
            }
            h.key("Esc", tr("保留原文", "Keep text"));
            if !self.chats[&self.current].blocks_shortcuts() {
                self.composer_action_hints(h, true);
            }
            return;
        }
        if self.search.read(cx).focus_handle(cx).is_focused(w) {
            h.name = tr("搜索会话", "Search conversations");
            let query = self.search.read(cx).value();
            if self.chats.keys().any(|&k| self.matches(k, &query)) {
                h.key("Enter", tr("打开首个匹配项", "Open first match"));
            }
            h.key("Esc", tr("清空并退出", "Clear and exit"));
            return;
        }
        let k = self.current;
        let chat = self.chats.get(&k);
        let blocked = chat.is_some_and(|c| c.blocks_shortcuts());
        let terminal = self
            .focused_terminal(w, cx)
            .and_then(|id| self.panels[&id].as_terminal());
        let editor = chat
            .and_then(|c| c.input_editor())
            .filter(|e| e.read(cx).focus_handle(cx).is_focused(w));
        let child = terminal.is_none()
            && editor.is_none()
            && !self.focus.is_focused(w)
            && w.focused(cx).is_some();
        if !child {
            for (action, text, enabled) in [
                (Search, tr("搜索会话", "Search"), !blocked),
                (Previous, tr("后退", "Back"), !blocked && self.position > 0),
                (
                    Next,
                    tr("前进", "Forward"),
                    !blocked && self.position + 1 < self.history.len(),
                ),
                (PrintHelp, tr("帮助", "Help"), true),
            ] {
                if enabled
                    && !self
                        .shortcuts
                        .active
                        .bindings(Scope::Global, action)
                        .is_empty()
                {
                    h.global.push((key(action), text.into()));
                }
            }
        }
        if let Some(tab) = terminal {
            h.name = tr("终端", "Terminal");
            let (selected, mouse) = tab.hint_state(cx);
            if tab.composing(cx) {
                h.global.clear();
                return;
            }
            if mouse {
                h.key("Shift+Drag", tr("选择文本", "Select text"));
            }
            if selected {
                let copy = if cfg!(target_os = "macos") {
                    "⌘C"
                } else {
                    "Ctrl+C / Ctrl+Shift+C"
                };
                h.key(copy, tr("复制", "Copy"));
            }
            if !selected || cfg!(target_os = "macos") {
                h.key("Ctrl+C", tr("中断", "Interrupt"));
            }
            h.key(primary_key!("V"), tr("粘贴", "Paste"));
            if chat.is_some() {
                h.key(key(NewTerminal), tr("新建终端", "New terminal"));
            } else {
                h.key(
                    key(NewDockTerminal),
                    tr("新建独立终端", "New dock terminal"),
                );
                h.key(key(PreviousTab), tr("上一标签", "Previous tab"));
                h.key(key(NextTab), tr("下一标签", "Next tab"));
            }
            if k != 0 {
                use crate::desktop::RowAction;
                let label = match self.shortcut_row_action(k) {
                    Some(RowAction::Delete) => {
                        tr("删除临时会话及工作区", "Delete session and workspace")
                    }
                    Some(RowAction::Hide) => tr("关闭并隐藏会话", "Close and hide conversation"),
                    _ => tr("关闭标签页", "Close tab"),
                };
                h.key(key(CloseTab), label);
            }
            return;
        }
        let Some(c) = chat else {
            h.name = tr("项目列表", "Projects");
            h.key(
                key(PreviousSession),
                tr("上一会话", "Previous conversation"),
            );
            h.key(key(NextSession), tr("下一会话", "Next conversation"));
            h.key(key(NewConversation), action_name(NewConversation));
            h.key(key(ToggleSidebar), tr("隐藏侧栏", "Hide sidebar"));
            if self.chats.is_empty() {
                h.key(key(NewDockTerminal), action_name(NewDockTerminal));
            }
            self.page_hints(h);
            return;
        };
        if c.composer
            .queue_edit
            .as_ref()
            .is_some_and(|e| e.editor.read(cx).focus_handle(cx).is_focused(w))
        {
            h.name = tr("编辑排队消息", "Edit queued message");
            h.key(primary_key!("V"), tr("粘贴", "Paste"));
            return;
        }
        if c.has_questions() && !c.panels.full && c.session.decision.is_none() {
            use component::WindowExt as _;
            let panel = c.questions.as_ref().unwrap();
            if w.focused_input(cx).is_none() {
                h.name = tr("回答问题", "Answer questions");
                if panel.collapsed {
                    h.key("Esc", tr("展开问题", "Expand questions"));
                } else {
                    if panel.has_options() {
                        h.key("1–9", tr("选择", "Select"));
                    }
                    h.key("Enter", tr("下一题 / 提交", "Next / Submit"));
                    h.key("Esc", tr("收起", "Collapse"));
                }
            } else if editor.is_some() {
                h.name = tr("草稿", "Draft");
                self.composer_action_hints(h, false);
            } else {
                h.name = tr("填写回答", "Write an answer");
            }
            return;
        }
        if let Some(editor) = editor {
            if blocked {
                if matches!(
                    c.session.decision,
                    Some((_, crate::port::DecisionReview::Recovery(_)))
                ) {
                    h.name = tr("继续会话", "Continue conversation");
                    h.key("Shift+Enter", tr("继续", "Continue"));
                    h.key("Esc", tr("取消", "Cancel"));
                } else {
                    h.name = tr("等待处理", "Needs attention");
                }
                h.key(key(CloseTab), tr("关闭标签页", "Close tab"));
                return;
            }
            h.name = if c.session.directory.is_some()
                && c.session.info.route.backend == e_runtime::BackendId::Pi
                && editor.read(cx).value().trim_start() == "/compact "
            {
                tr(
                    "压缩说明 / set-model / unset-model",
                    "Instructions / set-model / unset-model",
                )
            } else {
                tr("输入框", "Composer")
            };
            let map = &self.shortcuts.active;
            let working = c.session.status == Status::Working;
            if !editor.read(cx).selected_range().is_empty() {
                h.key(primary_key!("C"), tr("复制", "Copy"));
            }
            self.composer_action_hints(h, false);
            if c.can_interrupt() {
                let cancel = map.label(Scope::Message, CancelOrInterrupt);
                if cancel != "Esc" || (!c.panels.full && self.layout.maximized().is_none()) {
                    h.key(cancel, tr("停止", "Stop"));
                }
            }
            if !working {
                h.key(key(ChooseModel), tr("模型", "Model"));
                if c.route().model.is_some() {
                    h.key(key(ChooseEffort), tr("思考强度", "Effort"));
                }
                if c.remote.is_none() {
                    h.key(key(ToggleVoice), tr("语音输入", "Dictation"));
                }
            }
            return;
        }
        let contexts = w.context_stack();
        let preview = contexts.iter().any(|ctx| ctx.contains("Preview"));
        let transcript = contexts.iter().any(|ctx| ctx.contains("Transcript"));
        if child && !preview && !transcript {
            return;
        }
        let preview = c.pages_preview(preview || (!transcript && self.preview_focus == Some(k)));
        h.name = if preview {
            tr("工具预览", "Tool preview")
        } else {
            tr("会话正文", "Conversation")
        };
        if base::TextSelection::has_selection(w, cx) {
            h.key(primary_key!("C"), tr("复制", "Copy"));
        }
        self.page_hints(h);
        if !blocked && !child {
            h.key(key(TogglePreview), action_name(TogglePreview));
        }
    }

    fn composer_action_hints(&self, h: &mut Hints, completing: bool) {
        use KeyAction::*;
        let chat = &self.chats[&self.current];
        let label = |scope, action| {
            let label = self.shortcuts.active.label(scope, action);
            if !completing {
                return label;
            }
            label
                .split(" / ")
                .filter(|key| !matches!(*key, "Enter" | "Esc" | "Tab" | "↑" | "↓"))
                .collect::<Vec<_>>()
                .join(" / ")
        };
        if chat.send_blocker().is_none() {
            if chat.session.status == Status::Working {
                let asap = label(Scope::MessageWorking, SendAsap);
                let after = label(Scope::MessageWorking, SendAfterTurn);
                if chat.session.compacting {
                    h.key(
                        [asap, after]
                            .into_iter()
                            .filter(|s| !s.is_empty() && s != "—")
                            .collect::<Vec<_>>()
                            .join(" / "),
                        tr("排队发送", "Queue"),
                    );
                } else {
                    h.key(asap, action_name(SendAsap));
                    h.key(after, action_name(SendAfterTurn));
                }
            } else {
                h.key(label(Scope::MessageIdle, Send), action_name(Send));
            }
        }
        h.key(label(Scope::Message, NewLine), action_name(NewLine));
    }

    fn page_hints(&self, h: &mut Hints) {
        use KeyAction::*;
        for a in [PageUp, PageDown, MoveStart, MoveEnd] {
            h.key(self.shortcuts.hint(a), action_name(a));
        }
    }
}
