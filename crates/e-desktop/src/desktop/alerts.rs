use super::{Chat, Context, Desktop, Window, tr};
use async_channel::Sender;
use e_client::{
    activity::{Reminder, View},
    directory::{Mount, WorkspaceKey},
};
use e_runtime::session_activity::{Decision, Outcome};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};

#[cfg(windows)]
#[path = "alerts/windows.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "alerts/macos.rs"]
mod native;
mod sound;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    System,
    Sound,
    Off,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub mode: Mode,
    pub completed: bool,
    pub failed: bool,
    pub approval: bool,
    pub question: bool,
    pub soft: bool,
    pub volume: u8,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            mode: if cfg!(any(windows, target_os = "macos")) {
                Mode::System
            } else {
                Mode::Off
            },
            completed: true,
            failed: true,
            approval: true,
            question: true,
            soft: false,
            volume: 70,
        }
    }
}

impl Preferences {
    fn accepts(self, event: Reminder, foreground: bool, viewing: bool) -> bool {
        if self.mode == Mode::Off
            || foreground && (viewing || matches!(event, Reminder::Outcome(_)))
        {
            return false;
        }
        match event {
            Reminder::Decision(Decision::Approval) => self.approval,
            Reminder::Decision(Decision::Question) => self.question,
            Reminder::Outcome(Outcome::Completed) => self.completed,
            Reminder::Outcome(Outcome::Failed) => self.failed,
        }
    }
}

struct Target {
    mount: Option<Mount>,
    id: String,
}

impl Target {
    fn scope(&self) -> Option<&WorkspaceKey> {
        self.mount.as_ref().map(Mount::key)
    }

    fn accessible(&self, view: &View) -> bool {
        self.mount
            .as_ref()
            .is_none_or(|mount| mount.live() && view.ready(Some(mount.key())))
    }

    fn matches(&self, chat: &Chat) -> bool {
        self.scope() == chat.remote.as_ref() && self.id == chat.session.info.id
    }
}

enum Feedback {
    Error(String),
    #[cfg(any(windows, target_os = "macos"))]
    Click(u64),
    #[cfg(any(windows, target_os = "macos"))]
    Permission(bool),
}

pub(crate) struct Alerts {
    pub preferences: Preferences,
    pub allowed: Option<bool>,
    sender: Sender<Feedback>,
    shown: BTreeMap<u64, (Target, Reminder)>,
    #[cfg(any(windows, target_os = "macos"))]
    adapter: native::Adapter,
    #[cfg(any(windows, target_os = "macos"))]
    serial: u64,
}

impl Alerts {
    pub(super) fn new(
        mut preferences: Preferences,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Self {
        if preferences.mode == Mode::System && !cfg!(any(windows, target_os = "macos")) {
            preferences.mode = Mode::Off;
        }
        preferences.volume = preferences.volume.min(100);
        let (sender, events) = async_channel::bounded(64);
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(event) = events.recv().await {
                if view
                    .update_in(cx, |s, _w, cx| {
                        match event {
                            Feedback::Error(text) => s.local_error(text),
                            #[cfg(any(windows, target_os = "macos"))]
                            Feedback::Permission(granted) => s.alerts.allowed = Some(granted),
                            #[cfg(any(windows, target_os = "macos"))]
                            Feedback::Click(token) => s.open_alert(token, _w, cx),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            preferences,
            allowed: None,
            shown: BTreeMap::new(),
            sender,
            #[cfg(any(windows, target_os = "macos"))]
            adapter: Default::default(),
            #[cfg(any(windows, target_os = "macos"))]
            serial: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64,
        }
    }

    fn clear(&mut self, mut predicate: impl FnMut(&Target, Reminder) -> bool) {
        self.shown.retain(|&_token, (target, event)| {
            if !predicate(target, *event) {
                return true;
            }
            #[cfg(any(windows, target_os = "macos"))]
            self.adapter.remove(_token);
            false
        });
    }

    pub(crate) fn configure(&mut self, mode: Mode) {
        self.preferences.mode = mode;
        let prefs = self.preferences;
        self.clear(|_, event| mode != Mode::System || !prefs.accepts(event, false, false));
    }

    pub(crate) fn preview(&mut self) {
        self.deliver(
            None,
            Reminder::Outcome(Outcome::Completed),
            "e Desktop".into(),
        );
    }

    fn deliver(&mut self, target: Option<Target>, event: Reminder, body: String) {
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = (target, body);
        if self.preferences.mode == Mode::Sound {
            sound::play(self.preferences, event, self.sender.clone());
        }
        #[cfg(any(windows, target_os = "macos"))]
        if self.preferences.mode == Mode::System {
            let title = if target.is_none() {
                tr("测试通知", "Test notification")
            } else {
                match event {
                    Reminder::Decision(Decision::Approval) => tr("等待你的审批", "Approval needed"),
                    Reminder::Decision(Decision::Question) => {
                        tr("等待你的回答", "Question pending")
                    }
                    Reminder::Outcome(Outcome::Completed) => tr("任务已完成", "Task completed"),
                    Reminder::Outcome(Outcome::Failed) => tr("任务执行失败", "Task failed"),
                }
            };
            self.serial = self.serial.wrapping_add(1);
            let token = if target.is_some() { self.serial } else { 0 };
            if self.shown.len() >= 128
                && let Some((old, _)) = self.shown.pop_first()
            {
                self.adapter.remove(old);
            }
            match self.adapter.show(token, title, &body, self.sender.clone()) {
                Ok(()) => {
                    if let Some(target) = target {
                        self.shown.insert(token, (target, event));
                    }
                }
                Err(error) => {
                    let _ = self.sender.try_send(Feedback::Error(error.to_string()));
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn session_alerts_respect_focus_and_per_kind_preferences() {
    let result = Reminder::Outcome(Outcome::Completed);
    let decision = Reminder::Decision(Decision::Approval);
    for mode in [Mode::System, Mode::Sound] {
        let mut prefs = Preferences {
            mode,
            ..Default::default()
        };
        for (foreground, viewing, expect_result, expect_decision) in [
            (false, true, true, true),
            (false, false, true, true),
            (true, true, false, false),
            (true, false, false, true),
        ] {
            assert_eq!(prefs.accepts(result, foreground, viewing), expect_result);
            assert_eq!(
                prefs.accepts(decision, foreground, viewing),
                expect_decision
            );
        }
        prefs.approval = false;
        assert!(!prefs.accepts(decision, false, false));
        assert!(prefs.accepts(Reminder::Decision(Decision::Question), true, false));
        prefs.mode = Mode::Off;
        assert!(!prefs.accepts(Reminder::Outcome(Outcome::Failed), false, false));
    }
}

impl Drop for Alerts {
    fn drop(&mut self) {
        self.clear(|_, _| true);
        #[cfg(any(windows, target_os = "macos"))]
        self.adapter.remove(0);
        self.sender.close();
    }
}

impl Desktop {
    pub(super) fn clear_viewed_alert(&mut self) {
        if let Some(chat) = self.chats.get(&self.current) {
            self.alerts.clear(|target, _| target.matches(chat));
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn open_alert(&mut self, token: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some((target, _)) = self.alerts.shown.remove(&token) else {
            return;
        };
        self.alerts.adapter.remove(token);
        if !target.accessible(&self.activity)
            || target.scope().is_some_and(|ws| !self.remote_online(ws))
        {
            return;
        }
        cx.activate(true);
        w.activate_window();
        if let Some(key) = self
            .chats
            .iter()
            .find_map(|(&key, chat)| target.matches(chat).then_some(key))
        {
            self.open_sidebar_session(key, w, cx);
        } else if let Some(mount) = target.mount {
            self.open_remote_alert(mount.key(), target.id, w, cx);
        }
    }

    pub(super) fn receive_activity(&mut self, next: View, w: &Window) {
        let previous = std::mem::replace(&mut self.activity, next);
        if self.demo {
            return;
        }
        self.alerts.clear(|target, event| {
            let scope = target.scope();
            !target.accessible(&self.activity)
                || matches!(event, Reminder::Decision(_))
                    && !self
                        .activity
                        .get(scope, &target.id)
                        .is_some_and(|r| r.decision_pending())
        });
        for (mount, id, reading) in self.activity.readings() {
            let scope = mount.map(Mount::key);
            let Some(event) = reading.reminder_since(previous.get(scope, id)) else {
                continue;
            };
            let target = Target {
                mount: mount.cloned(),
                id: id.to_owned(),
            };
            self.alerts
                .clear(|old, _| old.scope() == scope && old.id == id);
            let viewing = self
                .chats
                .get(&self.current)
                .is_some_and(|chat| target.matches(chat));
            if !self
                .alerts
                .preferences
                .accepts(event, w.is_window_active(), viewing)
            {
                continue;
            }
            let body = self
                .chats
                .iter()
                .find(|(_, c)| target.matches(c))
                .map_or_else(
                    || "e Desktop".into(),
                    |(&key, chat)| {
                        let name = match scope {
                            Some(ws) => self
                                .devices
                                .data
                                .projects
                                .iter()
                                .find(|p| &p.key == ws)
                                .map(|p| p.label.as_str()),
                            None => chat.session.info.cwd.file_name().and_then(|s| s.to_str()),
                        };
                        let title = self.title(key);
                        name.map_or(title.clone(), |name| format!("{name} · {title}"))
                    },
                );
            self.alerts.deliver(Some(target), event, body);
        }
    }
}
