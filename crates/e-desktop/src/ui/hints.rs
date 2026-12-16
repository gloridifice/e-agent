use super::*;
use crate::i18n::action_name;
use e_frontend::key_mapping::{Action as KeyAction, Scope};
mod keys;
pub(super) use keys::{ShortcutView, menu_keys};

type Hint = (String, &'static str);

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
            self.local.push((label, text));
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

    fn render(self, height: Pixels, w: &Window, cx: &App) -> Div {
        let c = crate::theme::colors(cx);
        let unit = height * (1. / 24.);
        let inset = unit * 14.;
        let gap = unit * 19.;
        let size = unit * 12.;
        let font = typography::regular_font(cx);
        let text_width = |s: &str| keys::measure(s, font.clone(), size, w);
        let group = |(key, text): Hint, global: bool| {
            let (color, label) = if global {
                (rgb(c.activity_detail), c.activity)
            } else {
                (rgb(c.link_hover).opacity(0.75), c.activity_detail)
            };
            let (chord, width) = keys::keys(&key, size, color.into(), w, cx);
            let inner = unit * 5.;
            let item = row()
                .flex_none()
                .gap(inner)
                .text_color(rgb(label))
                .child(chord)
                .child(text);
            (item, width + inner + text_width(text) + gap)
        };
        let mut local: Vec<_> = self.local.into_iter().map(|h| group(h, false)).collect();
        let mut global: Vec<_> = self.global.into_iter().map(|h| group(h, true)).collect();
        let name = (!self.name.is_empty()).then(|| {
            (
                div().flex_none().child(self.name),
                text_width(self.name) + gap,
            )
        });
        let mut available = w.viewport_size().width - inset * 2. + gap;
        let mut name = name;
        for (_, width) in local.iter().chain(&global).chain(&name) {
            available -= *width;
        }
        while available < px(0.) {
            let removed = if global.len() > 1 {
                global.pop()
            } else if local.len() > 2 {
                local.pop()
            } else {
                global.pop().or_else(|| name.take()).or_else(|| local.pop())
            };
            let Some((_, width)) = removed else { break };
            available += width;
        }
        row()
            .absolute()
            .bottom(px(WORKSPACE_INSET * 0.5))
            .left_0()
            .right_0()
            .h(height)
            .px(inset)
            .gap(gap)
            .text_size(size)
            .line_height(height)
            .text_color(rgb(c.activity_detail))
            .whitespace_nowrap()
            .overflow_hidden()
            .children(name.into_iter().chain(local).map(|(view, _)| view))
            .when(!global.is_empty(), |bar| {
                bar.child(
                    row()
                        .ml_auto()
                        .gap(gap)
                        .flex_none()
                        .children(global.into_iter().map(|(view, _)| view)),
                )
            })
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
        hints.render(height, w, cx)
    }

    fn menu_hints(&self, menu: Menu, h: &mut Hints, w: &Window) {
        match menu {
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
            Menu::Help => {
                h.name = tr("帮助", "Help");
                h.close();
            }
            Menu::ConfirmChatPanels(..) | Menu::ConfirmDelete(_) | Menu::ConfirmTerminal(_) => {
                h.menu(tr("确认操作", "Confirmation"))
            }
            _ => h.menu(tr("菜单", "Menu")),
        }
    }

    fn collect_hints(&self, h: &mut Hints, w: &mut Window, cx: &mut Cx) {
        use KeyAction::*;
        let key = |a| self.shortcuts.hint(a);
        if self.viewer.is_some() {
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
        if let Some((name, has_rows)) = self.completion_hint(w, cx) {
            h.name = name;
            if has_rows {
                h.key("↑↓", tr("选择", "Select"));
                h.key("Tab / Enter", tr("确认", "Confirm"));
            }
            h.close();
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
        if self.voice.active().is_some() {
            h.name = tr("语音输入", "Dictation");
            if self.voice.recording() {
                h.key(key(ToggleVoice), tr("结束录音", "Finish recording"));
            }
            h.cancel();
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
            .and_then(|c| c.composer.editor.as_ref())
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
                    h.global.push((key(action), text));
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
                h.key("Ctrl+C / Ctrl+Shift+C", tr("复制", "Copy"));
            } else {
                h.key("Ctrl+C", tr("中断", "Interrupt"));
            }
            h.key("Ctrl+V", tr("粘贴", "Paste"));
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
            if !blocked {
                h.key(key(CloseTab), action_name(CloseTab));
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
            h.key("Ctrl+V", tr("粘贴", "Paste"));
            return;
        }
        if let Some(editor) = editor {
            if blocked {
                h.name = tr("等待处理", "Needs attention");
                return;
            }
            h.name = tr("输入框", "Composer");
            let map = &self.shortcuts.active;
            let working = c.session.status == Status::Working;
            if !editor.read(cx).selected_range().is_empty() {
                h.key("Ctrl+C", tr("复制", "Copy"));
            }
            if c.composer.pending.is_none() {
                if working {
                    let asap = map.label(Scope::MessageWorking, SendAsap);
                    let after = map.label(Scope::MessageWorking, SendAfterTurn);
                    if c.session.compacting {
                        h.key(
                            [asap, after]
                                .into_iter()
                                .filter(|s| s != "—")
                                .collect::<Vec<_>>()
                                .join(" / "),
                            tr("排队发送", "Queue"),
                        );
                    } else {
                        h.key(asap, action_name(SendAsap));
                        h.key(after, action_name(SendAfterTurn));
                    }
                } else {
                    h.key(map.label(Scope::MessageIdle, Send), action_name(Send));
                }
            }
            h.key(map.label(Scope::Message, NewLine), action_name(NewLine));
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
                h.key(key(ToggleVoice), tr("语音输入", "Dictation"));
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
            h.key("Ctrl+C", tr("复制", "Copy"));
        }
        self.page_hints(h);
        if !blocked && !child {
            h.key(key(TogglePreview), action_name(TogglePreview));
        }
    }

    fn page_hints(&self, h: &mut Hints) {
        use KeyAction::*;
        for a in [PageUp, PageDown, MoveStart, MoveEnd] {
            h.key(self.shortcuts.hint(a), action_name(a));
        }
    }
}
