use super::*;
use crate::port::Directory;
use e_runtime::bot::{Activity as TargetActivity, SessionLink, Snapshot, Stop};
use e_runtime::shared_session::Route;
use std::{rc::Rc, sync::Arc};

pub(crate) struct BotFrame {
    pub(super) profile: Profile,
    pub(super) activity: Activity,
    pub(super) snapshot: Rc<Snapshot>,
    index: Rc<e_agent_store::offline::BotIndex>,
    sessions: HashMap<String, Session>,
    targets: e_client::activity::View,
}

struct Session {
    status: Status,
    elapsed: Option<u64>,
    draft: bool,
    directory: Option<Arc<Directory>>,
    route: Route,
    cwd: PathBuf,
}

impl Desktop {
    // Status follows later manual work too. The Bot indicators count only current assignments.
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
                let reading = self.activity.get(None, &task.target);
                if let Some(key) = self.local_session(&task.target) {
                    let chat = &self.chats[&key];
                    if self.demo
                        || chat.session.connected
                        || reading.is_some()
                        || chat.session.connection_error.is_some()
                    {
                        return Some(self.row_status(chat).0);
                    }
                }
                if let Some(reading) = reading {
                    return Some(reading.status());
                }
                match live.map(|t| t.activity) {
                    Some(TargetActivity::Blocked) => Some(Status::Blocked),
                    Some(TargetActivity::Failed) => Some(Status::Failed),
                    Some(TargetActivity::Idle) => None,
                    None if self.bot_ui.index.last_failed.contains_key(&task.target) => None,
                    _ => Some(Status::Working),
                }
            })
    }

    pub(in crate::ui) fn bot_frame(&self, k: Key, cx: &App) -> Option<BotFrame> {
        let profile = self.bot_profile(k)?.clone();
        let chat = &self.chats[&k];
        let show_sessions = chat.panels.active == crate::desktop::PanelTab::Status
            && !chat.panels_collapsed()
            && chat
                .panels
                .status
                .as_ref()
                .is_some_and(|status| !status.sessions_folded);
        let sessions = if show_sessions {
            self.chats
                .values()
                .filter(|chat| {
                    chat.remote.is_none()
                        && (chat.session.connected
                            || self.demo
                            || chat.session.connection_error.is_some()
                            || self.activity.get(None, &chat.session.info.id).is_some())
                })
                .map(|chat| {
                    let peer = &chat.session;
                    let (status, elapsed) = self.row_status(chat);
                    let directory =
                        if chat.can_interrupt() && !peer.stopping && peer.waiting.is_empty() {
                            peer.directory.clone()
                        } else {
                            None
                        };
                    (
                        peer.info.id.clone(),
                        Session {
                            status,
                            elapsed,
                            draft: drafted(chat, cx),
                            directory,
                            route: peer.info.route.clone(),
                            cwd: peer.info.cwd.clone(),
                        },
                    )
                })
                .collect()
        } else {
            HashMap::new()
        };
        Some(BotFrame {
            profile,
            activity: Activity::new(&self.chats[&k]),
            snapshot: self.bots.clone(),
            targets: self.activity.clone(),
            index: self.bot_ui.index.clone(),
            sessions,
        })
    }

    pub(in crate::ui) fn open_assignment(&mut self, target: &str, w: &mut Window, cx: &mut Cx) {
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

fn session_model(dispatch: &Route, current: &Route) -> String {
    let default = tr("模型默认", "Model default");
    let now = tr("当前", "Now");
    if let (Some(from), Some(to)) = (&dispatch.model, &current.model)
        && dispatch.backend == current.backend
        && from.provider == to.provider
        && from.model == to.model
    {
        let effort = from.reasoning_effort.as_deref().unwrap_or(default);
        let mut label = format!("{} · {effort}", from.model);
        if from.reasoning_effort != to.reasoning_effort {
            let live = to.reasoning_effort.as_deref().unwrap_or(default);
            label.push_str(&format!(" · {now}: {live}"));
        }
        return label;
    }
    let live = current.model.as_ref().map_or_else(
        || current.backend.display_name().to_owned(),
        |m| {
            format!(
                "{} · {}",
                m.model,
                m.reasoning_effort.as_deref().unwrap_or(default)
            )
        },
    );
    let Some(model) = &dispatch.model else {
        return live;
    };
    let mut original = profile::route_label(dispatch);
    if model.reasoning_effort.is_none() {
        original.push_str(&format!(" · {default}"));
    }
    format!("{original} · {now}: {live}")
}

impl BotFrame {
    pub(in crate::ui) fn tail(&self, key: Key, w: &mut Window, cx: &App) -> Option<Div> {
        self.activity.busy.then(|| self.activity.badge(key, w, cx))
    }

    pub(super) fn session_row(
        &self,
        owner: Key,
        link: &SessionLink,
        available_width: f32,
        branches: &Branches,
        w: &mut Window,
        cx: &mut Cx,
    ) -> impl IntoElement + use<> {
        let c = crate::theme::colors(cx);
        let compact = available_width <= 288.;
        let narrow = available_width <= 320.;
        let peer = self.sessions.get(&link.target);
        let (state, elapsed) = if let Some(peer) = peer {
            (peer.status, peer.elapsed)
        } else if let Some(live) = self.targets.get(None, &link.target) {
            (live.status(), live.working_seconds())
        } else {
            // A saved running assignment is not evidence that its actor still exists.
            let failed = self
                .index
                .last_failed
                .get(&link.target)
                .copied()
                .unwrap_or_else(|| {
                    self.snapshot
                        .tasks
                        .iter()
                        .find(|t| t.target == link.target && t.owner == self.profile.id)
                        .is_some_and(|t| {
                            matches!(t.state, TaskState::Failed | TaskState::Uncertain)
                        })
                });
            (if failed { Status::Failed } else { Status::Idle }, None)
        };
        let route = peer
            .map(|p| &p.route)
            .filter(|r| r.model.is_some())
            .or_else(|| self.index.routes.get(&link.target))
            .unwrap_or(&link.route);
        let cwd = peer.map_or(&link.cwd, |p| &p.cwd);
        let model = session_model(&link.route, route);
        let target = link.target.clone();
        let folder = cwd.file_name().unwrap_or(cwd.as_os_str()).to_string_lossy();
        let location = branches.local_name(cwd).unwrap_or(&folder);
        let details = format!("{model} / {location}");
        let hint = format!(
            "{} · {}\n{details}\n{}",
            tr("打开会话", "Open session"),
            link.title,
            cwd.display()
        );
        let name = link
            .route
            .model
            .as_ref()
            .or(route.model.as_ref())
            .map_or(route.backend.display_name(), |m| m.model.as_str());
        let muted = model.find(name).map(|start| {
            (
                start..start + name.len(),
                HighlightStyle {
                    color: Some(mix(c.text_muted, c.text_secondary, 0.4).into()),
                    ..Default::default()
                },
            )
        });
        let body = row()
            .w_full()
            .min_w_0()
            .child(
                agent_mark(route.backend)
                    .text_color(rgb(c.text_secondary))
                    .opacity(0.72)
                    .size(px(16.))
                    .mr(px(9.)),
            )
            .child(
                column()
                    .id(format!("bot-session-label-{target}"))
                    .tooltip(tooltip(hint))
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(type_size(13.))
                            .line_height(type_size(20.))
                            .child(link.title.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_color(rgb(c.text_secondary))
                            .text_size(type_size(11.))
                            .line_height(type_size(16.))
                            .child(StyledText::new(details).with_highlights(muted)),
                    ),
            );
        let time = elapsed.map(|seconds| {
            div()
                .flex_none()
                .font(mono_font(cx))
                .text_size(mono(cx, 11.))
                .when(compact, |time| time.line_height(mono(cx, 13.)))
                .text_color(rgb(c.text_muted))
                .child(elapsed_label(seconds))
        });
        let mut controls = row().flex_none().gap(px(6.4)).child(status(
            "bot-target",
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
            controls = controls.child(
                div()
                    .flex_none()
                    .opacity(if fence.is_some() { 1. } else { 0.5 })
                    .child(
                        tool(w, cx, "bot-stop", Glyph::Square, label).on_click(click(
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
        let actions_gap = px(if compact {
            5.6
        } else if narrow {
            6.4
        } else {
            8.8
        });
        let actions = match (time, compact) {
            (Some(time), true) => column()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .child(time)
                .child(controls),
            (Some(time), false) => row().flex_none().gap(px(6.4)).child(time).child(controls),
            (None, _) => controls,
        };
        row()
            .id(format!("bot-session-{target}"))
            .flex_none()
            .w_full()
            .overflow_hidden()
            .rounded(px(crate::theme::radius(cx).md.into()))
            .px(px(if narrow { 6. } else { 9. }))
            .py(px(8.))
            .cursor_pointer()
            .text_color(mix(c.text_secondary, c.text, 0.42))
            .hover(move |s| {
                s.bg(rgb(c.hover).opacity(NAV_HOVER))
                    .text_color(rgb(c.text))
            })
            .aria_label(format!(
                "{}: {}",
                tr("打开会话", "Open session"),
                link.title
            ))
            .child(body.child(actions.ml(actions_gap)))
            .on_click(click(cx, move |s, w, cx| s.open_assignment(&target, w, cx)))
    }
}
