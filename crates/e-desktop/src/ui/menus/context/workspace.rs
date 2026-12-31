use super::*;
use crate::desktop::RowAction;

impl Entry {
    fn command(label: &'static str, op: Op, s: &Desktop) -> Self {
        let shortcut = op.shortcut(s);
        let mark = match op {
            Op::Close(_) => MenuMark::Icon(Glyph::Close),
            Op::Rename(_) => MenuMark::Icon(Glyph::Pencil),
            Op::Copy(_) => MenuMark::Icon(Glyph::Copy),
            Op::HiddenProjects => MenuMark::Icon(Glyph::EyeOff),
            Op::Fold(_) => MenuMark::Icon(Glyph::Minus),
            Op::Max(_) if s.layout.maximized().is_some() => MenuMark::Icon(Glyph::Minimize),
            Op::Max(_) => MenuMark::Icon(Glyph::Maximize),
            Op::Reset => MenuMark::Icon(Glyph::RotateCcw),
            Op::Preview(_) => MenuMark::Icon(Glyph::PanelRight),
            _ => MenuMark::Plain,
        };
        let mut entry = Self::new(label, move |s, w, cx| s.execute(op.clone(), w, cx));
        entry.mark = mark;
        entry.shortcut = shortcut;
        entry
    }

    fn close(k: Key, s: &Desktop) -> Self {
        let terminal = s.panels.contains_key(&k);
        let mut item = Self::command(
            if terminal {
                tr("关闭终端", "Close terminal")
            } else {
                tr("关闭标签页", "Close tab")
            },
            Op::Close(k),
            s,
        );
        if s.layout
            .dock(s.layout.focused())
            .is_none_or(|d| d.active != k)
        {
            item.shortcut = None;
        }
        item
    }
}

impl Desktop {
    pub(in crate::ui) fn project_context(&mut self, i: usize, w: &mut Window, cx: &mut Cx) {
        let Some(path) = self.projects.get(i).cloned() else {
            return;
        };
        let dir = path.clone();
        let folder = path.clone();
        let mut rows = vec![
            Entry::new(tr("新建会话", "New conversation"), move |s, w, cx| {
                s.create(dir.clone(), None, w, cx)
            })
            .icon(Glyph::Plus),
            Entry::new(workspace_label(), move |_, _, cx| {
                open_workspace(&folder, cx)
            })
            .icon(Glyph::FolderOpen),
            Entry::copy(
                tr("复制工作区绝对路径", "Copy absolute workspace path"),
                path.to_string_lossy().into_owned(),
            ),
        ];
        let bot = self.project_bot(&path);
        let (label, request) = if let Some(bot) = bot {
            (
                if bot.hidden {
                    tr("显示 Bot", "Show Bot")
                } else {
                    tr("隐藏 Bot", "Hide Bot")
                },
                e_runtime::bot::Request::Visibility {
                    id: bot.id.clone(),
                    hidden: !bot.hidden,
                },
            )
        } else {
            (
                tr("添加 Bot（实验性）", "Add Bot (Experimental)"),
                e_runtime::bot::Request::Create { cwd: path.clone() },
            )
        };
        let project = path.clone();
        rows.insert(
            1,
            Entry::new(crate::ui::project_memory::label(), move |s, w, cx| {
                s.open_project_memory(
                    e_runtime::project_memory::Target::Workspace(project.clone()),
                    w,
                    cx,
                );
            })
            .icon(Glyph::BookOpen),
        );
        let project = path.clone();
        rows.insert(
            1,
            Entry::new(label, move |s, _, _| {
                if s.projects.contains(&project)
                    && !s.hidden_projects.contains_key(&project)
                    && s.deleting_project.as_ref() != Some(&project)
                {
                    s.request_bot(request.clone());
                }
            })
            .icon(match bot {
                None => Glyph::Bot,
                Some(bot) if bot.hidden => Glyph::Eye,
                Some(_) => Glyph::EyeOff,
            })
            .enabled(self.bot_ui.pending.is_none()),
        );
        for (label, op) in [
            (tr("隐藏该项目", "Hide project"), Op::Hide),
            (tr("删除该项目…", "Delete project…"), Op::ConfirmDelete),
        ] {
            let project = path.clone();
            let delete = matches!(op, Op::ConfirmDelete);
            if delete && bot.is_some() {
                continue;
            }
            let entry = Entry::new(label, move |s, w, cx| {
                s.menu_project = Some(project.clone());
                s.execute(op.clone(), w, cx);
            });
            rows.push(if delete {
                entry.danger()
            } else {
                entry.icon(Glyph::EyeOff)
            });
        }
        self.open_context(rows, w, cx);
    }

    pub(in crate::ui) fn session_context(&mut self, key: Key, w: &mut Window, cx: &mut Cx) {
        let Some(chat) = self.chats.get(&key) else {
            return;
        };
        let local = chat.remote.is_none();
        let info = &chat.session.info;
        let path = info.cwd.clone();
        let mut rows = vec![Entry::new(
            tr("打开会话", "Open conversation"),
            move |s, w, cx| {
                if s.chats.contains_key(&key) {
                    s.open_sidebar_session(key, w, cx);
                }
            },
        )];
        if let Some(bot) = self.bot_profile(key) {
            let id = bot.id.clone();
            rows.push(
                Entry::new(tr("Bot 资料…", "Bot profile…"), move |s, w, cx| {
                    s.open_bot_profile(key, false, w, cx)
                })
                .icon(Glyph::Pencil),
            );
            rows.push(
                Entry::new(tr("隐藏 Bot", "Hide Bot"), move |s, _, _| {
                    s.request_bot(e_runtime::bot::Request::Visibility {
                        id: id.clone(),
                        hidden: true,
                    });
                })
                .icon(Glyph::EyeOff)
                .enabled(self.bot_ui.pending.is_none()),
            );
            self.open_context(rows, w, cx);
            return;
        }
        if local {
            rows.push(Entry::command(
                tr("重命名会话…", "Rename conversation…"),
                Op::Rename(key),
                self,
            ));
        }
        rows.push(Entry::copy(
            tr("复制会话标题", "Copy conversation title"),
            self.title(key),
        ));
        if !info.id.is_empty() {
            rows.push(Entry::copy(
                tr("复制会话 ID", "Copy conversation ID"),
                info.id.clone(),
            ));
        }
        if local {
            rows.push(
                Entry::copy(
                    tr("复制工作目录路径", "Copy working directory"),
                    path.to_string_lossy().into_owned(),
                )
                .icon(Glyph::Link),
            );
            rows.push(
                Entry::new(workspace_label(), move |_, _, cx| open_workspace(&path, cx))
                    .icon(Glyph::FolderOpen),
            );
        }
        if self.is_open_chat(key) {
            rows.push(Entry::close(key, self));
        }
        if let Some(action) = self.row_action(key).filter(|_| !chat.session.stopping) {
            let label = match action {
                RowAction::Hide => tr("隐藏会话", "Hide conversation"),
                RowAction::Delete => tr(
                    "删除临时会话及工作区",
                    "Delete temporary conversation and workspace",
                ),
                RowAction::ForceEnd => tr("强制结束会话任务…", "Force End session work…"),
                RowAction::Stop => tr("停止会话及子任务", "Stop conversation and child tasks"),
            };
            let entry = Entry::new(label, move |s, w, cx| s.run_row_action(key, action, w, cx));
            rows.push(if action == RowAction::Hide {
                entry.icon(Glyph::EyeOff)
            } else {
                entry.danger()
            });
        }
        self.open_context(rows, w, cx);
    }

    pub(in crate::ui) fn tab_context(&mut self, id: Id, key: Key, w: &mut Window, cx: &mut Cx) {
        if key == 0 {
            return self.strip_context(id, w, cx);
        }
        let Some(dock) = self.layout.dock(id) else {
            return;
        };
        let Some(at) = dock.tabs.iter().position(|k| *k == key) else {
            return;
        };
        let mut rows = vec![Entry::close(key, self)];
        if self.chats.contains_key(&key) {
            let chats: Vec<_> = dock
                .tabs
                .iter()
                .copied()
                .filter(|k| self.chats.contains_key(k))
                .collect();
            let others = chats.iter().copied().filter(|&k| k != key).collect();
            let right = dock.tabs[at + 1..]
                .iter()
                .copied()
                .filter(|k| self.chats.contains_key(k))
                .collect();
            for (label, keys) in [
                (
                    tr("关闭其他会话标签页", "Close other conversation tabs"),
                    others,
                ),
                (
                    tr("关闭右侧会话标签页", "Close conversation tabs to the right"),
                    right,
                ),
                (
                    tr("关闭全部会话标签页", "Close all conversation tabs"),
                    chats,
                ),
            ] {
                if !keys.is_empty() {
                    rows.push(Entry::new(label, move |s, w, cx| {
                        if s.layout
                            .dock(id)
                            .is_some_and(|d| keys.iter().all(|k| d.tabs.contains(k)))
                        {
                            s.close_group(&keys, w, cx);
                        }
                    }));
                }
            }
            if self.bot_profile(key).is_some() {
                rows.push(
                    Entry::new(tr("Bot 资料…", "Bot profile…"), move |s, w, cx| {
                        s.open_bot_profile(key, false, w, cx)
                    })
                    .icon(Glyph::Pencil),
                );
            } else if self.remote_workspace(key).is_none() {
                rows.push(Entry::command(
                    tr("重命名会话…", "Rename conversation…"),
                    Op::Rename(key),
                    self,
                ));
            }
            rows.push(Entry::command(
                tr("复制会话内容", "Copy conversation"),
                Op::Copy(key),
                self,
            ));
        } else if self.panel_target().is_some() {
            rows.push(
                Entry::new(
                    tr("移回会话…", "Move to conversation…"),
                    move |s, w, cx| {
                        if s.panel_place(key) == Some(PanelPlace::Dock) {
                            s.popup(Menu::ReturnPanel(key), w, cx);
                        }
                    },
                )
                .icon(Glyph::MessageSquare),
            );
        }
        if dock.tabs.len() > 1 {
            for (label, zone, icon) in [
                (tr("向右拆分", "Split right"), Zone::Right, Glyph::Columns2),
                (tr("向下拆分", "Split down"), Zone::Bottom, Glyph::Rows2),
            ] {
                rows.push(
                    Entry::new(label, move |s, w, cx| {
                        if s.layout
                            .dock(id)
                            .is_some_and(|d| d.tabs.len() > 1 && d.tabs.contains(&key))
                        {
                            s.layout.move_tabs(
                                id,
                                Some(key),
                                DropTarget {
                                    dock: Some(id),
                                    zone,
                                    hint: Rect::default(),
                                },
                            );
                            s.sync_current();
                            s.focus_active_surface(w, cx);
                        }
                    })
                    .icon(icon),
                );
            }
        }
        self.open_context(rows, w, cx);
    }

    pub(in crate::ui) fn strip_context(&mut self, id: Id, w: &mut Window, cx: &mut Cx) {
        let Some(dock) = self.layout.dock(id) else {
            return;
        };
        let workspace = self
            .remote_workspace(if dock.active == 0 {
                self.current
            } else {
                dock.active
            })
            .cloned();
        let local = workspace.is_none();
        let dir = self
            .chats
            .get(&dock.active)
            .map(|c| c.session.info.cwd.clone())
            .or_else(|| {
                self.panels
                    .get(&dock.active)?
                    .as_terminal()
                    .map(|t| t.cwd.clone())
            })
            .unwrap_or_else(|| self.cwd());
        let mut rows = vec![
            Entry::new(tr("新建会话", "New conversation"), move |s, w, cx| {
                if let Some(ref ws) = workspace {
                    s.new_remote(ws, Some(id), w, cx);
                } else {
                    s.create(dir.clone(), Some(id), w, cx)
                }
            })
            .icon(Glyph::Plus),
        ];
        if local {
            rows.push(
                Entry::new(
                    tr("新建 Dock 终端", "New dock terminal"),
                    move |s, w, cx| {
                        if let Some(d) = s.layout.dock(id) {
                            s.activate(d.active, Some(id), w, cx);
                            s.new_terminal(PanelPlace::Dock, w, cx);
                        }
                    },
                )
                .icon(Glyph::Terminal),
            );
        }
        if dock.tabs.contains(&0) {
            rows.push(Entry::command(
                tr("已隐藏项目…", "Hidden projects…"),
                Op::HiddenProjects,
                self,
            ));
        }
        let mut layout = self.layout.clone();
        layout.toggle_fold(id);
        if layout.dock(id).is_some_and(|d| d.folded.is_some()) {
            rows.push(Entry::command(
                tr("折叠 Dock", "Fold dock"),
                Op::Fold(id),
                self,
            ));
        }
        rows.push(Entry::command(
            if self.layout.maximized().is_some() {
                tr("还原 Dock", "Restore dock")
            } else {
                tr("最大化 Dock", "Maximize dock")
            },
            Op::Max(id),
            self,
        ));
        rows.push(Entry::command(
            tr("恢复默认布局", "Reset layout"),
            Op::Reset,
            self,
        ));
        self.open_context(rows, w, cx);
    }

    pub(in crate::ui) fn panel_context(
        &mut self,
        chat: Key,
        tab: PanelTab,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(c) = self.chats.get(&chat) else {
            return;
        };
        let full = c.panels_full();
        let mut rows = vec![];
        if let PanelTab::Instance(k) = tab {
            rows.push(Entry::close(k, self));
            rows.push(
                Entry::new(
                    tr("移至工作区 Dock", "Move terminal to dock"),
                    move |s, w, cx| {
                        if s.panel_place(k) == Some(PanelPlace::Conversation(chat)) {
                            s.move_panel(k, PanelPlace::Dock, w, cx);
                        }
                    },
                )
                .icon(Glyph::PanelTop),
            );
        }
        let label = if full {
            tr("还原会话面板", "Restore conversation panels")
        } else {
            tr("最大化会话面板", "Maximize conversation panels")
        };
        rows.push(
            Entry::new(label, move |s, w, cx| {
                if let PanelTab::Instance(k) = tab
                    && s.panel_place(k) != Some(PanelPlace::Conversation(chat))
                {
                    return;
                }
                s.select_panel(chat, tab, w, cx);
                s.toggle_panel_size(chat, full, w, cx);
            })
            .icon(if full {
                Glyph::Minimize
            } else {
                Glyph::Maximize
            }),
        );
        if matches!(tab, PanelTab::Preview | PanelTab::Status) {
            rows.push(Entry::command(
                tr("收起会话面板", "Collapse conversation panels"),
                Op::Preview(chat),
                self,
            ));
        }
        self.open_context(rows, w, cx);
    }
}
