use super::*;
use crate::{i18n::tr, ui::HistoryKind};
use std::path::Path;

impl Desktop {
    pub(crate) fn hide_project(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.projects.contains(&path) && !self.project_busy(&path) {
            let latest = self.hidden_projects.values().filter_map(|at| *at).max();
            self.hidden_projects
                .insert(path, Some(hidden_timestamp(latest)));
        }
        cx.notify();
    }

    pub(crate) fn restore_project(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.project_busy(path) && self.hidden_projects.remove(path).is_some() {
            self.collapsed.remove(path);
        }
        cx.notify();
    }

    pub(super) fn project_busy(&mut self, path: &std::path::Path) -> bool {
        if self.deleting_project.as_deref() == Some(path) {
            self.report(Notification::new(
                Source::Local,
                Kind::Transient,
                Level::Info,
                None,
                tr(
                    "正在删除此项目的会话，请稍后再试",
                    "Deleting this project's sessions. Try again later.",
                ),
            ));
            return true;
        }
        false
    }

    pub(crate) fn delete_project_history(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.projects.contains(&path) {
            return;
        }
        cx.notify();
        if self.project_bot(&path).is_some() || self.bot_ui.pending.is_some() {
            self.local_error(tr(
                "此项目包含 Bot 或有 Bot 操作待完成，不能删除项目历史。",
                "Project history is protected by a Bot or a pending Bot operation.",
            ));
            return;
        }
        if self.deleting_project.is_some() || self.deleting_session.is_some() {
            self.local_error(tr(
                "请等待上一次历史删除完成",
                "Wait for the current history deletion to finish.",
            ));
            return;
        }
        let chats = self
            .chats
            .iter()
            .filter(|(_, c)| c.remote.is_none() && c.session.info.cwd == path);
        if chats.clone().any(|(&key, c)| {
            self.voice.active(key) || c.composer.pending.is_some() || c.composer.has_draft(cx)
        }) {
            self.local_error(tr(
                "项目中有未发送的草稿或待确认的消息，请先处理",
                "Resolve unsent drafts and pending messages in this project first.",
            ));
        } else if chats
            .clone()
            .any(|(&key, c)| self.is_open_chat(key) || c.busy() || c.session.stopping)
        {
            self.local_error(tr(
                "请先等待项目任务结束并关闭该项目的所有标签页",
                "Wait for project tasks to finish and close all tabs for this project first.",
            ));
        } else {
            let cached: Vec<_> = chats
                .filter_map(|(&key, c)| c.composer.editor.is_some().then_some(key))
                .collect();
            for key in cached {
                if !self.dispatch(Command::Detach(key)) {
                    return;
                }
                self.retire(key);
            }
            if self.dispatch(Command::DeleteProject(path.clone())) {
                self.deleting_project = Some(path);
            }
        }
    }

    pub(crate) fn in_project_history(&self, key: Key, project: &std::path::Path) -> bool {
        self.chats.get(&key).is_some_and(|chat| {
            chat.remote.is_none()
                && self.bot_profile(key).is_none()
                && !chat.session.info.temporary
                && !chat.session.info.id.is_empty()
                && chat.session.info.group() == project
                && chat.session.settled == Some(Settlement::Hidden)
        })
    }

    pub(crate) fn restore_session_row(&mut self, key: Key, cx: &mut Context<Self>) {
        if self.deleting_session != Some(key)
            && self
                .menu_project
                .as_ref()
                .is_some_and(|p| self.in_project_history(key, p))
        {
            self.reveal(key);
            cx.notify();
        }
    }

    pub(crate) fn delete_hidden_session(&mut self, key: Key, cx: &mut Context<Self>) {
        if self.deleting_session.is_some()
            || self.deleting_project.is_some()
            || !self
                .menu_project
                .as_ref()
                .is_some_and(|p| self.in_project_history(key, p))
        {
            return;
        }
        let chat = &self.chats[&key];
        if chat.busy()
            || chat.session.stopping
            || chat.composer.editor.is_some()
            || self.is_open_chat(key)
            || self.voice.active(key)
        {
            self.local_error(tr(
                "会话仍在使用，请稍后重试",
                "Session is still in use. Try again later.",
            ));
            return;
        }
        let id = chat.session.info.id.clone();
        let command = Command::DeleteSession(key, chat.session.info.cwd.clone(), id.clone());
        self.deleting_session = Some(key);
        if let Some(drafts) = &self.drafts {
            let drained = drafts.flush(&id);
            cx.spawn(async move |view, cx| {
                let ready = match drained {
                    Some(drained) => drained.await == Ok(true),
                    None => false,
                };
                let _ = view.update(cx, |s, cx| {
                    if !ready {
                        s.session_deleted(
                            key,
                            Err(tr(
                                "无法确认草稿已保存，未删除会话",
                                "Draft save could not be confirmed. Session kept.",
                            )
                            .into()),
                        );
                    } else if !s.dispatch(command) {
                        s.deleting_session = None;
                    }
                    cx.notify();
                });
            })
            .detach();
        } else if !self.dispatch(command) {
            self.deleting_session = None;
        }
        cx.notify();
    }

    pub(super) fn session_deleted(&mut self, key: Key, result: Result<(), String>) {
        if self.deleting_session != Some(key) {
            return;
        }
        self.deleting_session = None;
        if let Err(error) = result {
            self.local_error(error);
            return;
        }
        if let Some(chat) = self.chats.remove(&key) {
            self.reminders.remove_local(&chat.session.info.id);
            self.aliases.remove(&chat.session.info.id);
            self.statuses.remove(&chat.session.info.id);
            self.forget_missing_history();
            self.publish_visibility();
        }
    }

    pub(super) fn project_deleted(&mut self, path: PathBuf, result: Result<(), String>) {
        if self.deleting_project.as_ref() != Some(&path) {
            return;
        }
        self.deleting_project = None;
        if let Err(message) = result {
            self.local_error(format!("{}{}{message}", path.display(), tr("：", ": ")));
            return;
        }
        self.report(Notification::new(
            Source::Local,
            Kind::Transient,
            Level::Success,
            None,
            format!(
                "{}: {}",
                tr("项目历史已删除", "Project history deleted"),
                path.display()
            ),
        ));
        // The project history panel addresses rows by path, not menu indices.
        if !matches!(self.menu, Some((Menu::History(HistoryKind::Projects), _))) {
            self.menu = None;
        }
        self.projects.retain(|p| *p != path);
        self.bot_ui.roots.remove(&path);
        self.hidden_projects.remove(&path);
        self.heights
            .remove(&crate::ui::ProjectKey::Local(path.clone()));
        self.collapsed.remove(&path);
        self.chats.retain(|_, chat| {
            if chat.remote.is_some() || chat.session.info.cwd != path {
                return true;
            }
            self.reminders.remove_local(&chat.session.info.id);
            self.aliases.remove(&chat.session.info.id);
            self.statuses.remove(&chat.session.info.id);
            false
        });
        self.forget_missing_history();
        self.dispatch(Command::List);
    }

    fn forget_missing_history(&mut self) {
        self.position = self
            .history
            .iter()
            .take(self.position)
            .filter(|key| self.chats.contains_key(key))
            .count();
        self.history.retain(|key| self.chats.contains_key(key));
        self.position = self.position.min(self.history.len().saturating_sub(1));
    }
}
