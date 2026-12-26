use super::*;
use crate::port::Directory;
use e_runtime::bot::{Activity as TargetActivity, SessionLink, Snapshot, Stop};
use e_runtime::shared_session::Route;
use std::{rc::Rc, sync::Arc};

pub(crate) struct BotFrame {
    pub(super) profile: Profile,
    pub(super) activity: Activity,
    assignment_working: bool,
    snapshot: Rc<Snapshot>,
    index: Rc<e_agent_store::offline::BotIndex>,
    sessions: HashMap<String, Session>,
}

struct Session {
    status: Status,
    draft: bool,
    directory: Option<Arc<Directory>>,
    route: Route,
    cwd: PathBuf,
}

impl Desktop {
    // A card follows later manual work too; the Bot indicators follow only its current dispatch.
    pub(super) fn assignment_states<'a>(
        &'a self,
        profile: &'a Profile,
    ) -> impl Iterator<Item = Status> + 'a {
        self.bots
            .tasks
            .iter()
            .enumerate()
            .filter_map(move |(index, task)| {
                if task.state != TaskState::Running
                    || task.owner != profile.id
                    || self.bots.tasks[..index]
                        .iter()
                        .any(|newer| newer.target == task.target)
                {
                    return None;
                }
                let live = self.bots.live.get(&task.target);
                if live
                    .and_then(|t| t.stop.as_ref())
                    .is_some_and(|stop| stop.owner != task.owner || stop.task != task.id)
                {
                    return None;
                }
                match live.map(|t| t.activity) {
                    Some(TargetActivity::Blocked) => Some(Status::Blocked),
                    Some(TargetActivity::Failed) => Some(Status::Failed),
                    Some(TargetActivity::Idle) => None,
                    _ => self
                        .local_session(&task.target)
                        .map(|k| &self.chats[&k].session)
                        .filter(|s| s.connected || self.demo)
                        .map(|s| s.status)
                        .or_else(|| {
                            (live.is_some()
                                || !self.bot_ui.index.last_failed.contains_key(&task.target))
                            .then_some(Status::Working)
                        }),
                }
            })
    }

    pub(in crate::ui) fn bot_frame(&self, k: Key, cx: &App) -> Option<BotFrame> {
        let profile = self.bot_profile(k)?.clone();
        let sessions = self
            .chats
            .values()
            .filter(|chat| chat.remote.is_none() && (chat.session.connected || self.demo))
            .map(|chat| {
                let peer = &chat.session;
                let directory = if chat.can_interrupt() && !peer.stopping && peer.waiting.is_empty()
                {
                    peer.directory.clone()
                } else {
                    None
                };
                (
                    peer.info.id.clone(),
                    Session {
                        status: peer.status,
                        draft: drafted(chat, cx),
                        directory,
                        route: peer.info.route.clone(),
                        cwd: peer.info.cwd.clone(),
                    },
                )
            })
            .collect();
        let assignment_working = self
            .assignment_states(&profile)
            .any(Status::session_working);
        Some(BotFrame {
            assignment_working,
            profile,
            activity: Activity::new(&self.chats[&k]),
            snapshot: self.bots.clone(),
            index: self.bot_ui.index.clone(),
            sessions,
        })
    }

    pub(super) fn open_assignment(&mut self, target: &str, w: &mut Window, cx: &mut Cx) {
        if let Some(key) = self
            .local_session(target)
            .filter(|&key| self.bot_profile(key).is_none())
        {
            self.open_sidebar_session(key, w, cx);
        } else {
            self.dispatch(Command::List);
            self.local_error(tr(
                "目标会话尚不可用，正在刷新会话列表",
                "Session unavailable. Refreshing the session list.",
            ));
        }
    }

    fn stop_assignment(
        &mut self,
        owner: Key,
        target: &str,
        stop: &Stop,
        directory: &Arc<Directory>,
    ) {
        let Some(key) = self.local_session(target).filter(|&key| {
            let chat = &self.chats[&key];
            self.bot_profile(owner).is_some_and(|p| p.id == stop.owner)
                && self.bot_profile(key).is_none()
                && self.bots.live.get(target).and_then(|s| s.stop.as_ref()) == Some(stop)
                && chat.can_interrupt()
                && chat.session.waiting.is_empty()
                && !chat.session.stopping
                && chat
                    .session
                    .directory
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, directory))
        }) else {
            self.local_error(tr(
                "任务已变化，请打开会话查看",
                "Task changed. Open its session to review.",
            ));
            return;
        };
        if self.dispatch(Command::StopAssignment(
            key,
            stop.clone(),
            directory.clone(),
        )) {
            self.chats.get_mut(&key).unwrap().session.stopping = true;
        }
    }
}

impl BotFrame {
    pub(in crate::ui) fn tail(&self, key: Key, w: &mut Window, cx: &App) -> Option<Div> {
        if self.activity.busy {
            return Some(self.activity.badge(key, w, cx));
        }
        (self.activity.mood == Mood::Work || self.assignment_working)
            .then(|| Activity::working().badge(key, w, cx))
    }

    fn state(&self, id: &str) -> Status {
        if let Some(session) = self.sessions.get(id) {
            return session.status;
        }
        match self.snapshot.live.get(id).map(|target| target.activity) {
            Some(TargetActivity::Working) => Status::Working,
            Some(TargetActivity::Blocked) => Status::Blocked,
            Some(TargetActivity::Background) => Status::ChildrenOnly,
            Some(TargetActivity::Failed) => Status::Failed,
            _ if self.index.last_failed.get(id) == Some(&true) => Status::Failed,
            _ if self.index.last_failed.contains_key(id) => Status::Idle,
            Some(TargetActivity::Idle) => Status::Idle,
            None => match self
                .snapshot
                .tasks
                .iter()
                .find(|task| task.target == id && task.owner == self.profile.id)
                .map(|t| t.state)
            {
                Some(TaskState::Running) => Status::Working,
                Some(TaskState::Failed | TaskState::Uncertain) => Status::Failed,
                _ => Status::Idle,
            },
        }
    }

    pub(crate) fn card(
        &self,
        owner: Key,
        token: usize,
        link: &SessionLink,
        w: &mut Window,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let c = crate::theme::colors(cx);
        let peer = self.sessions.get(&link.target);
        let state = self.state(&link.target);
        let route = peer
            .map(|p| &p.route)
            .filter(|r| r.model.is_some())
            .or_else(|| self.index.routes.get(&link.target))
            .unwrap_or(&link.route);
        let cwd = peer.map_or(&link.cwd, |p| &p.cwd);
        let model = route.model.as_ref().map_or_else(
            || route.backend.display_name().to_owned(),
            |m| {
                m.reasoning_effort.as_ref().map_or_else(
                    || m.model.clone(),
                    |effort| format!("{} · {effort}", m.model),
                )
            },
        );
        let target = link.target.clone();
        let folder = cwd
            .file_name()
            .unwrap_or(cwd.as_os_str())
            .to_string_lossy()
            .into_owned();
        let mut body = row()
            .w_full()
            .min_w_0()
            .gap(px(9.))
            .child(
                agent_mark(route.backend)
                    .text_color(rgb(c.text_secondary))
                    .size(px(18.)),
            )
            .child(
                column()
                    .id(("bot-session-label", token))
                    .tooltip(tooltip(tr("打开会话", "Open session")))
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(type_size(14.))
                            .line_height(type_size(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(link.title.clone()),
                    )
                    .child(
                        row()
                            .w_full()
                            .min_w_0()
                            .gap(px(5.))
                            .text_color(rgb(c.text_secondary))
                            .text_size(type_size(12.))
                            .line_height(type_size(17.))
                            .child(div().min_w_0().truncate().child(model))
                            .child(glyph(Glyph::Folder, 13.).flex_none())
                            .child(div().min_w_0().truncate().child(folder)),
                    ),
            )
            .child(status(
                ("bot-target", token),
                state,
                peer.is_some_and(|p| p.draft),
                w,
                cx,
            ));
        if state == Status::Working {
            let fence = self
                .snapshot
                .live
                .get(&link.target)
                .and_then(|s| s.stop.as_ref())
                .filter(|s| s.owner == self.profile.id)
                .cloned()
                .zip(peer.and_then(|p| p.directory.clone()));
            let label = if fence.is_some() {
                tr("停止任务", "Stop task")
            } else {
                tr(
                    "请打开目标会话，确认控制权后停止",
                    "Open the session and check control before stopping",
                )
            };
            let id = target.clone();
            body = body.child(
                div()
                    .flex_none()
                    .opacity(if fence.is_some() { 1. } else { 0.5 })
                    .child(
                        tool(w, cx, ("bot-stop", token), Glyph::Square, label).on_click(click(
                            cx,
                            move |s, _, _| {
                                if let Some((stop, dir)) = &fence {
                                    s.stop_assignment(owner, &id, stop, dir);
                                }
                            },
                        )),
                    ),
            );
        }
        bot_art::card(cx)
            .id(("bot-card", token))
            .flex_none()
            .w(px(440.))
            .max_w_full()
            .overflow_hidden()
            .px(px(12.))
            .py(px(9.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(c.hover)))
            .aria_label(format!(
                "{}: {}",
                tr("打开会话", "Open session"),
                link.title
            ))
            .child(
                body.child(
                    glyph(Glyph::ChevronRight, 14.)
                        .flex_none()
                        .text_color(rgb(c.text_secondary)),
                ),
            )
            .on_click(click(cx, move |s, w, cx| s.open_assignment(&target, w, cx)))
    }
}
