use super::*;
mod preview;
use crate::correction::{self, Error as CorrectionError, Fixture, Request, Worker};
use crate::voice::{
    Config, Event, Job,
    downloads::{Action, Manager, Phase, Progress},
};
pub(super) use preview::VoicePreview;
use std::{
    collections::HashMap,
    future::{Future, poll_fn},
    ops::Range,
    path::PathBuf,
    pin::pin,
    task::Poll,
};
use yummy_gpui::kit::component::{
    IndexPath,
    input::{InputState, TextareaState},
    select::{SelectEvent, SelectItem, SelectState},
};

pub(super) async fn correction_reply<T>(
    reply: async_channel::Receiver<Result<T, CorrectionError>>,
    timer: impl Future<Output = ()>,
) -> Result<T, CorrectionError> {
    let mut timer = pin!(timer);
    let mut result = pin!(reply.recv());
    poll_fn(|cx| {
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(CorrectionError::Timeout));
        }
        result
            .as_mut()
            .poll(cx)
            .map(|r| r.unwrap_or(Err(CorrectionError::Busy)))
    })
    .await
}

fn draft_excerpt(draft: &str, cursor: usize) -> Option<String> {
    let cursor = draft.floor_char_boundary(cursor.min(draft.len()));
    let before = &draft[..cursor];
    let after = &draft[cursor..];
    let start = before
        .char_indices()
        .rev()
        .nth(999)
        .map_or(0, |(offset, _)| offset);
    let end = after
        .char_indices()
        .nth(1000)
        .map_or(after.len(), |(offset, _)| offset);
    let excerpt = &draft[start..cursor + end];
    (!excerpt.trim().is_empty()).then(|| excerpt.to_owned())
}

pub(super) fn size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1e6)
    } else {
        format!("{} KB", bytes / 1000)
    }
}
impl Progress {
    pub(crate) fn label(&self) -> &'static str {
        match self.phase {
            Phase::Connecting => tr("正在连接…", "Connecting…"),
            Phase::Downloading => tr("正在下载", "Downloading"),
            Phase::Retrying => tr("正在重试…", "Retrying…"),
            Phase::Verifying => tr("正在校验…", "Verifying…"),
            Phase::Installing => tr("正在安装…", "Installing…"),
            Phase::Paused => tr("下载已暂停", "Download paused"),
            Phase::Cleaning => tr("正在清理临时文件…", "Cleaning temporary files…"),
            Phase::Cancelled => tr(
                "已取消，临时文件已清理",
                "Cancelled · temporary files removed",
            ),
            Phase::Done => tr("✓ 下载完成", "✓ Download complete"),
            Phase::Failed(_) | Phase::Error(_) => tr("操作失败", "Operation failed"),
            Phase::Checking => tr("正在处理…", "Working…"),
            Phase::CleanupFailed(_) => tr("临时文件清理失败", "Cleanup failed"),
            Phase::Removed => tr("删除完成", "Removed"),
        }
    }
    pub(crate) fn eta(&self) -> String {
        if self.phase != Phase::Downloading || self.speed == 0 {
            return String::new();
        }
        format!(
            " · {} {}",
            tr("预计剩余", "Remaining"),
            elapsed_label(self.total.saturating_sub(self.bytes).div_ceil(self.speed))
        )
    }
    pub(crate) fn color(&self, cx: &App) -> Rgba {
        let c = crate::theme::colors(cx);
        match self.phase {
            Phase::Done => rgb(c.success),
            Phase::Error(_) | Phase::Failed(_) | Phase::CleanupFailed(_) => rgb(c.error),
            Phase::Downloading
                if self.speed == 0 && self.since.elapsed() > Duration::from_secs(8) =>
            {
                rgb(c.error)
            }
            Phase::Downloading if self.speed < 100_000 => mix(c.warning, c.error, 0.5),
            Phase::Downloading if self.speed < 1_000_000 => rgb(c.warning),
            Phase::Downloading => rgb(c.accent),
            _ => rgb(c.text_secondary),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum CorrectionAdapter {
    None,
    DeepSeek,
}

impl SelectItem for CorrectionAdapter {
    type Value = Self;

    fn title(&self) -> SharedString {
        match self {
            Self::None => tr("无", "None"),
            Self::DeepSeek => "DeepSeek",
        }
        .into()
    }

    fn value(&self) -> &Self {
        self
    }
}

pub(crate) struct Dictation {
    pub config: Config,
    pub(super) correction_adapter: Entity<SelectState<Vec<CorrectionAdapter>>>,
    pub fields: [Entity<InputState>; 5],
    pub rules: Entity<TextareaState>,
    pub correction_key: Entity<InputState>,
    pub correction_worker: Option<Worker>,
    pub correction_status: Option<&'static str>,
    pub correction_busy: bool,
    fixture: bool,
    notices: HashMap<Key, (u64, SharedString)>,
    pub dir: PathBuf,
    pub downloads: Manager,
    pub acknowledged: Option<Instant>,
    pub confirm: Option<Action>,
    pub message: Option<String>,
    serial: u64,
    space: Option<(Key, Instant)>,
    sessions: HashMap<Key, Session>,
}
struct Session {
    id: u64,
    held: bool,
    conversation: String,
    editor: Entity<TextareaState>,
    original: String,
    selection: Range<usize>,
    job: Job,
    correction: Option<Task<()>>,
    preview: VoicePreview,
    text: String,
    pending_insert: Option<Result<(), CorrectionError>>,
}
impl Session {
    fn stop(&mut self) {
        self.held = false;
        if self.preview.recording() {
            self.preview.transcribing();
            self.job.stop();
        }
    }
}
impl Dictation {
    pub fn new(config: Config, dir: PathBuf, demo: bool, w: &mut Window, cx: &mut Cx) -> Self {
        let (downloads, events) = Manager::new(dir.clone(), demo);
        cx.spawn_in(w, async move |view, cx| {
            while events.recv().await.is_ok() {
                let Ok(done) = view.update_in(cx, |s, _, cx| {
                    cx.notify();
                    s.voice
                        .downloads
                        .snapshot()
                        .is_some_and(|p| p.phase == Phase::Done)
                }) else {
                    break;
                };
                if done {
                    let view = view.clone();
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .timer(Duration::from_secs(10))
                            .await;
                        let _ = view.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                }
            }
        })
        .detach();
        let fields = [
            &config.endpoint,
            &config.cloud_model,
            &config.key_env,
            &config.vocabulary,
            &config.mirror,
        ]
        .map(|value| cx.new(|cx| InputState::new(w, cx).default_value(value.clone())));
        let correction_adapter = cx.new(|cx| {
            SelectState::new(
                vec![CorrectionAdapter::None, CorrectionAdapter::DeepSeek],
                Some(IndexPath::new(usize::from(config.correction.enabled))),
                w,
                cx,
            )
        });
        cx.subscribe_in(&correction_adapter, w, |s, _, event, w, cx| {
            let SelectEvent::Confirm(adapter) = event;
            let enabled = matches!(adapter, Some(CorrectionAdapter::DeepSeek));
            s.voice.config.correction.enabled = enabled;
            if !enabled {
                s.voice.clear_key(w, cx);
                s.voice.correction_status = None;
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(
            &correction_adapter,
            w,
            |s, picker, _: &DismissEvent, w, cx| {
                if picker.focus_handle(cx).is_focused(w) {
                    w.focus(&s.focus, cx);
                }
            },
        )
        .detach();
        Self {
            correction_adapter,
            rules: cx.new(|cx| {
                TextareaState::new(w, cx)
                    .auto_grow(1, 4)
                    .default_value(config.correction.rules.clone())
            }),
            correction_key: cx.new(|cx| InputState::new(w, cx).masked(true)),
            correction_worker: (!demo).then(|| Worker::start(None)),
            correction_status: None,
            correction_busy: false,
            fixture: false,
            notices: HashMap::new(),
            config,
            fields,
            dir,
            downloads,
            acknowledged: None,
            confirm: None,
            message: None,
            serial: 0,
            space: None,
            sessions: HashMap::new(),
        }
    }
    pub fn settings(&self, cx: &App) -> Config {
        let [endpoint, cloud_model, key_env, vocabulary, mirror] = self
            .fields
            .each_ref()
            .map(|field| field.read(cx).value().trim().to_owned());
        let key_env = if key_env
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            key_env
        } else {
            String::new()
        };
        Config {
            endpoint,
            cloud_model,
            key_env,
            vocabulary,
            mirror,
            correction: correction::Settings {
                rules: self.rules.read(cx).value().trim().to_owned(),
                ..self.config.correction.clone()
            },
            ..self.config.clone()
        }
    }
    pub(crate) fn clear_key(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.correction_key.read(cx).value().is_empty() {
            self.correction_key = cx.new(|cx| InputState::new(w, cx).masked(true));
        }
    }
    pub(crate) fn set_fixture(&mut self, fixture: Fixture) {
        self.fixture = true;
        self.correction_worker = Some(Worker::start(Some(fixture)));
    }
    pub(super) fn notice(&self, key: Key) -> Option<SharedString> {
        self.notices.get(&key).map(|(_, label)| label.clone())
    }
    pub fn space_pending(&self) -> bool {
        self.space.is_some()
    }
    pub(crate) fn disarm_space(&mut self) {
        self.space = None;
    }
    pub(super) fn recording(&self, key: Key) -> bool {
        self.sessions
            .get(&key)
            .is_some_and(|s| s.preview.recording())
    }
    pub(super) fn preview(&self, key: Key) -> Option<VoicePreview> {
        self.sessions.get(&key).map(|s| s.preview.clone())
    }
    pub fn active(&self, key: Key) -> bool {
        self.sessions.contains_key(&key)
    }
    pub(crate) fn leave_chat(&mut self, key: Key) {
        if self.space.is_some_and(|(owner, _)| owner == key) {
            self.disarm_space();
        }
        if let Some(session) = self.sessions.get_mut(&key) {
            session.stop();
        }
    }
    pub(crate) fn focus_chat(&mut self, key: Key) {
        if self.space.is_some_and(|(owner, _)| owner != key) {
            self.disarm_space();
        }
        for (&owner, session) in &mut self.sessions {
            if owner != key {
                session.stop();
            }
        }
    }
}

impl Desktop {
    pub(super) fn cancel_voice(&mut self, key: Key) {
        self.voice.sessions.remove(&key);
    }
    fn voice_owner(&self, key: Key) -> Option<&Session> {
        let session = self.voice.sessions.get(&key)?;
        let chat = self.chats.get(&key)?;
        (chat.composer.editor.as_ref() == Some(&session.editor)
            && (session.conversation.is_empty() || chat.session.info.id == session.conversation))
            .then_some(session)
    }
    pub(crate) fn voice_at_exit(&self, key: Key) -> Option<&str> {
        self.voice_owner(key)
            .map(|s| s.text.as_str())
            .filter(|s| !s.is_empty())
    }
    pub(crate) fn voice_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) -> bool {
        let key = e.keystroke.key.as_str();
        if key != "space" || e.keystroke.modifiers.modified() {
            if self.voice.space.is_some() {
                self.voice_space_up(w, cx);
            }
            return false;
        }
        if self.voice.space.is_some() || self.voice.sessions.values().any(|s| s.held) {
            return true;
        }
        if e.is_held
            || !self.voice.config.hold_space
            || self.menu.is_some()
            || self.viewer.is_some()
            || self.voice.active(self.current)
        {
            return false;
        }
        let k = self.current;
        let Some(editor) = self.chats.get(&k).and_then(|c| c.input_editor()).cloned() else {
            return false;
        };
        if !editor.read(cx).focus_handle(cx).is_focused(w)
            || editor.update(cx, |ed, cx| ed.marked_text_range(w, cx).is_some())
        {
            return false;
        }
        let armed = (k, Instant::now());
        self.voice.space = Some(armed);
        cx.spawn_in(w, async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            let _ = view.update_in(cx, |s, w, cx| {
                if s.voice.space == Some(armed) {
                    s.voice.space = None;
                    if s.current == k
                        && s.menu.is_none()
                        && editor.read(cx).focus_handle(cx).is_focused(w)
                    {
                        s.toggle_voice(k, true, w, cx);
                    }
                }
            });
        })
        .detach();
        true
    }
    pub(crate) fn voice_space_up(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some((k, _)) = self.voice.space.take()
            && let Some(editor) = self.chats.get(&k).and_then(|c| c.input_editor()).cloned()
            && editor.read(cx).focus_handle(cx).is_focused(w)
        {
            editor.update(cx, |ed, cx| ed.replace(" ", w, cx));
        } else if let Some(session) = self.voice.sessions.values_mut().find(|s| s.held) {
            session.stop();
            cx.notify();
        }
    }
    pub(crate) fn toggle_voice(&mut self, k: Key, held: bool, w: &mut Window, cx: &mut Cx) {
        if let Some(session) = self.voice.sessions.get_mut(&k) {
            session.stop();
            cx.notify();
            return;
        }
        if self.current != k {
            self.activate(k, None, w, cx);
            if self.current != k {
                return;
            }
        }
        let Some(editor) = self.chats.get(&k).and_then(|c| c.input_editor()).cloned() else {
            return;
        };
        let config = self.voice.settings(cx);
        if !self.demo
            && (!config.ready(&self.voice.dir)
                || (!config.cloud
                    && self
                        .voice
                        .downloads
                        .resource(config.selected())
                        .engine_error
                        .is_some()))
        {
            self.popup(Menu::Settings, w, cx);
            self.menu_index = 4;
            self.voice.message = Some(
                if config.cloud {
                    tr(
                        "请检查服务地址、模型和密钥环境变量",
                        "Check endpoint, model and API key environment variable",
                    )
                } else {
                    tr(
                        "请选择并下载本地模型，或配置云端听写",
                        "Download a local model or configure cloud dictation",
                    )
                }
                .into(),
            );
            cx.notify();
            return;
        }
        if editor.update(cx, |ed, cx| ed.marked_text_range(w, cx).is_some()) {
            return;
        }
        cx.focus_view(&editor, w);
        let job = if self.demo {
            Job::preview(
                if self.voice.fixture {
                    Fixture::RAW
                } else {
                    tr(
                        "模拟听写：请帮我总结一下这个项目最近的改动。",
                        "Simulated dictation: Summarize the recent changes to this project.",
                    )
                },
                self.voice.fixture,
            )
        } else {
            Job::record(config, self.voice.dir.clone())
        };
        let events = job.events.clone();
        self.voice.serial += 1;
        self.voice.notices.remove(&k);
        let id = self.voice.serial;
        self.voice.sessions.insert(
            k,
            Session {
                id,
                held,
                conversation: self.chats[&k].session.info.id.clone(),
                original: editor.read(cx).value().to_string(),
                selection: editor.read(cx).selected_range(),
                editor,
                job,
                correction: None,
                preview: VoicePreview::new(self.demo),
                text: String::new(),
                pending_insert: None,
            },
        );
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            loop {
                let event = events.recv().await.ok();
                if view
                    .update_in(cx, |s, w, cx| s.voice_event(k, id, event, w, cx))
                    .ok()
                    != Some(true)
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn voice_event(
        &mut self,
        k: Key,
        id: u64,
        event: Option<Event>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        if self.voice.sessions.get(&k).is_none_or(|s| s.id != id) {
            return false;
        }
        cx.notify();
        if self.voice_owner(k).is_none() {
            self.cancel_voice(k);
            return false;
        }
        let session = self.voice.sessions.get_mut(&k).unwrap();
        match event {
            Some(Event::Level(level)) if session.preview.recording() => {
                session.preview.level(level)
            }
            Some(Event::Partial(text)) if !text.trim().is_empty() => {
                if session.preview.recording() {
                    session.preview.partial(text.clone());
                }
                session.text = text;
            }
            Some(Event::Transcribing) => session.stop(),
            Some(Event::Final(text)) if !text.trim().is_empty() => {
                session.text = text;
                self.correct_voice(k, w, cx);
                return false;
            }
            Some(Event::Error(_) | Event::Final(_)) | None => {
                if self.demo && !self.voice.fixture {
                    self.cancel_voice(k);
                } else if session.text.is_empty() {
                    let error = match event {
                        Some(Event::Error(error)) => error,
                        _ => tr("未识别到语音", "No speech detected").into(),
                    };
                    self.cancel_voice(k);
                    self.voice_notice(k, id, error.into(), w, cx);
                } else {
                    self.finish_voice(k, Ok(()), w, cx);
                    return false;
                }
                self.finish_hidden_chat(k, cx);
                return false;
            }
            _ => (),
        }
        true
    }
    fn correct_voice(&mut self, k: Key, w: &mut Window, cx: &mut Cx) {
        let deadline = Instant::now() + correction::DEADLINE;
        let session = &self.voice.sessions[&k];
        let id = session.id;
        let config = self.voice.settings(cx);
        let Some(worker) = self
            .voice
            .correction_worker
            .as_ref()
            .filter(|_| config.correction.enabled && self.remote_workspace(k).is_none())
        else {
            self.finish_voice(k, Ok(()), w, cx);
            return;
        };
        let (draft, history) = if config.correction.use_context {
            let draft = draft_excerpt(&session.original, session.selection.start);
            let history = e_server::storage::ConversationId::parse(&session.conversation)
                .ok()
                .and_then(|conversation| {
                    if self.demo {
                        return None;
                    }
                    let (reply, history) = tokio::sync::oneshot::channel();
                    self.commands
                        .try_send(Command::ReadDictationContext(conversation, reply))
                        .ok()?;
                    Some(history)
                });
            (draft, history)
        } else {
            (None, None)
        };
        let request = Request {
            utterance: session.text.clone(),
            draft,
            vocabulary: config.vocabulary,
            rules: config.correction.rules,
        };
        let result = match worker.correct(request, history, deadline) {
            Ok(result) => result,
            Err(error) => {
                self.finish_voice(k, Err(error), w, cx);
                return;
            }
        };
        let session = self.voice.sessions.get_mut(&k).unwrap();
        session.preview.correcting();
        session.correction = Some(cx.spawn_in(w, async move |view, cx| {
            let result = correction_reply(
                result,
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now())),
            )
            .await;
            let _ = view.update_in(cx, |s, w, cx| {
                let Some(session) = s.voice.sessions.get_mut(&k).filter(|s| s.id == id) else {
                    return;
                };
                let status = result.map(|text| session.text = text);
                s.finish_voice(k, status, w, cx);
            });
        }));
        cx.notify();
    }
    fn finish_voice(
        &mut self,
        k: Key,
        status: Result<(), CorrectionError>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let session = self.voice.sessions.get_mut(&k).unwrap();
        session.stop();
        session.pending_insert = Some(status);
        self.insert_voice(k, w, cx);
    }
    pub(crate) fn insert_voice(&mut self, k: Key, w: &mut Window, cx: &mut Cx) {
        let Some(status) = self.voice.sessions.get(&k).and_then(|s| s.pending_insert) else {
            return;
        };
        let Some(session) = self.voice_owner(k) else {
            self.cancel_voice(k);
            cx.notify();
            return;
        };
        if session
            .editor
            .update(cx, |e, cx| e.marked_text_range(w, cx).is_some())
        {
            return;
        }
        let session = self.voice.sessions.remove(&k).unwrap();
        session.editor.update(cx, |editor, cx| {
            if editor.value().as_ref() == session.original
                && editor.selected_range() == session.selection
            {
                editor.replace(session.text, w, cx);
            } else {
                editor.insert(session.text, w, cx);
            }
        });
        if let Err(error) = status {
            let label = if error == CorrectionError::Timeout {
                tr(
                    "校正超时，已插入原始听写",
                    "Correction timed out. Inserted the original dictation.",
                )
            } else {
                tr(
                    "校正失败，已插入原始听写",
                    "Correction failed. Inserted the original dictation.",
                )
            };
            self.voice_notice(k, session.id, label.into(), w, cx);
        }
        self.finish_hidden_chat(k, cx);
        cx.notify();
    }
    fn voice_notice(&mut self, k: Key, id: u64, label: SharedString, w: &mut Window, cx: &mut Cx) {
        self.voice.notices.insert(k, (id, label));
        cx.spawn_in(w, async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = view.update_in(cx, |s, _, cx| {
                if s.voice
                    .notices
                    .get(&k)
                    .is_some_and(|&(owner, _)| owner == id)
                {
                    s.voice.notices.remove(&k);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn voice_indicator(&self, w: &mut Window, cx: &Cx) -> Option<impl IntoElement> {
        let p = self.voice.downloads.snapshot()?;
        if self.voice.acknowledged == Some(p.since)
            || matches!(p.phase, Phase::Removed | Phase::Checking)
        {
            return None;
        }
        let label = match p.phase {
            Phase::Done if p.since.elapsed() >= Duration::from_secs(10) => "✓".into(),
            Phase::Downloading => format!("↓ {}% · {}/s", p.percent(), size(p.speed)),
            _ => p.label().to_owned(),
        };
        let hint = format!(
            "{} · {} · {} / {}{}",
            p.model.label,
            p.label(),
            size(p.bytes),
            size(p.total),
            p.eta()
        );
        Some(
            ghost_button(w, cx, "voice-progress")
                .text_size(type_size(11.))
                .text_color(p.color(cx))
                .max_w(px(174.))
                .overflow_hidden()
                .child(div().truncate().child(label))
                .tooltip(e_native_ui::components::tooltip(hint))
                .on_click(click(cx, move |s, w, cx| {
                    s.popup(Menu::Settings, w, cx);
                    s.menu_index = 4;
                    s.voice.config.cloud = false;
                    s.voice.config.sensevoice = p.model.id == "sensevoice";
                    if !s.voice.config.sensevoice {
                        s.voice.config.model = p.model.id.into();
                    }
                    s.voice.confirm = None;
                    s.voice.message = None;
                    if !p.pending() || matches!(p.phase, Phase::Failed(_) | Phase::CleanupFailed(_))
                    {
                        s.voice.acknowledged = Some(p.since);
                    }
                })),
        )
    }
}
