use super::*;
use crate::i18n::tr;

impl Desktop {
    pub fn hide_project(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.projects.get(index) {
            self.hidden_projects.insert(path.clone());
        }
        self.menu = None;
        cx.notify();
    }

    pub fn restore_project(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.projects.get(index) {
            self.hidden_projects.remove(path);
            self.collapsed.remove(path);
        }
        self.menu = None;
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

    pub fn delete_project(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
        let Some(path) = self.projects.get(index).cloned() else {
            return;
        };
        if self.deleting_project.is_some() {
            self.local_error(tr(
                "请等待上一个项目删除完成",
                "Wait for the previous project deletion to finish.",
            ));
            return;
        }
        let chats = self
            .chats
            .iter()
            .filter(|(_, c)| c.session.info.cwd == path);
        if chats.clone().any(|(&key, c)| {
            self.voice.active(key)
                || c.composer.pending.is_some()
                || !c.composer.attachments.files.is_empty()
                || c.composer
                    .editor
                    .as_ref()
                    .is_some_and(|e| !e.read(cx).value().is_empty())
        }) {
            self.local_error(tr(
                "项目中有未发送的草稿或待确认的消息，请先处理",
                "Resolve unsent drafts and pending messages in this project first.",
            ));
        } else if self.chats.iter().any(|(&key, c)| {
            c.session.info.cwd == path && (self.is_open_chat(key) || c.busy() || c.session.stopping)
        }) {
            self.local_error(tr(
                "请先等待项目任务结束并关闭该项目的所有标签页",
                "Wait for project tasks to finish and close all tabs for this project first.",
            ));
        } else {
            let cached: Vec<_> = self
                .chats
                .iter()
                .filter_map(|(&key, c)| {
                    (c.session.info.cwd == path && c.composer.editor.is_some()).then_some(key)
                })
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
        // Project menus use indices. Invalidate them before compacting the vector.
        self.menu = None;
        self.projects.retain(|p| *p != path);
        self.hidden_projects.remove(&path);
        self.heights
            .remove(&crate::ui::ProjectKey::Local(path.clone()));
        self.collapsed.remove(&path);
        self.chats.retain(|_, chat| {
            if chat.session.info.cwd != path {
                return true;
            }
            self.aliases.remove(&chat.session.info.id);
            self.statuses.remove(&chat.session.info.id);
            false
        });
        self.position = self
            .history
            .iter()
            .take(self.position)
            .filter(|key| self.chats.contains_key(key))
            .count();
        self.history.retain(|key| self.chats.contains_key(key));
        self.position = self.position.min(self.history.len().saturating_sub(1));
        self.dispatch(Command::List);
    }
}
