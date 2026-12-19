use super::*;
mod preview;
use crate::correction::{self, Error as CorrectionError, Fixture, Request, Worker};
use crate::voice::{
    Config, Event, Job,
    downloads::{Action, Manager, Phase, Progress},
};
pub(super) use preview::VoicePreview;
use std::{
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
    notice: Option<(Key, &'static str)>,
    pub dir: PathBuf,
    pub downloads: Manager,
    pub acknowledged: Option<Instant>,
    pub confirm: Option<Action>,
    pub message: Option<String>,
    serial: u64,
    space: Option<(Key, Instant)>,
    session: Option<Session>,
}
struct Session {
    key: Key,
    held: bool,
    conversation: String,
    editor: Entity<TextareaState>,
    original: String,
    selection: Range<usize>,
    job: Job,
    correction: Option<Task<()>>,
    preview: VoicePreview,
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
            notice: None,
            config,
            fields,
            dir,
            downloads,
            acknowledged: None,
            confirm: None,
            message: None,
            serial: 0,
            space: None,
            session: None,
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
    pub(super) fn notice(&self, key: Key) -> Option<&'static str> {
        self.notice
            .filter(|(owner, _)| *owner == key)
            .map(|(_, label)| label)
    }
    pub fn space_pending(&self) -> bool {
        self.space.is_some()
    }
    pub(super) fn recording(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.preview.recording())
    }
    pub(super) fn preview(&self, key: Key) -> Option<VoicePreview> {
        self.session
            .as_ref()
            .filter(|s| s.key == key)
            .map(|s| s.preview.clone())
    }
    pub fn active(&self) -> Option<Key> {
        self.session.as_ref().map(|s| s.key)
    }
}

impl Desktop {
    pub(crate) fn cancel_voice(&mut self) {
        self.voice.space = None;
        self.voice.session = None;
    }
    pub(crate) fn cancel_voice_for_editor(&mut self, key: Key, editor: &Entity<TextareaState>) {
        if self
            .voice
            .session
            .as_ref()
            .is_some_and(|session| session.key == key && &session.editor == editor)
        {
            self.cancel_voice();
        }
    }
    pub(crate) fn validate_voice_editor(
        &mut self,
        key: Key,
        editor: &Entity<TextareaState>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.voice.session.as_ref().is_some_and(|session| {
            session.key == key
                && &session.editor == editor
                && !self.voice_editor_valid(session, w, cx)
        }) {
            self.cancel_voice();
            cx.notify();
        }
    }
    fn voice_editor_valid(&self, session: &Session, w: &mut Window, cx: &mut Cx) -> bool {
        self.current == session.key
            && (self.demo || w.is_window_active())
            && self.chats.get(&session.key).is_some_and(|chat| {
                chat.session.info.id == session.conversation
                    && chat.composer.editor.as_ref() == Some(&session.editor)
            })
            && session.editor.read(cx).focus_handle(cx).is_focused(w)
            && session.editor.update(cx, |editor, cx| {
                editor.value().as_ref() == session.original
                    && editor.selected_range() == session.selection
                    && editor.marked_text_range(w, cx).is_none()
            })
    }
    pub(crate) fn voice_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) -> bool {
        let key = e.keystroke.key.as_str();
        if key == "escape" && self.voice.session.is_some() {
            self.cancel_voice();
            return true;
        }
        if key != "space" || e.keystroke.modifiers.modified() {
            if self.voice.space.is_some() {
                self.voice_space_up(w, cx);
            }
            return false;
        }
        if self.voice.space.is_some() || self.voice.session.as_ref().is_some_and(|s| s.held) {
            return true;
        }
        if e.is_held
            || !self.voice.config.hold_space
            || self.menu.is_some()
            || self.viewer.is_some()
            || self.voice.session.is_some()
        {
            return false;
        }
        let k = self.current;
        let Some(editor) = self.chats.get(&k).and_then(|c| c.composer.editor.clone()) else {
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
            && let Some(editor) = self.chats.get(&k).and_then(|c| c.composer.editor.clone())
            && editor.read(cx).focus_handle(cx).is_focused(w)
        {
            editor.update(cx, |ed, cx| ed.replace(" ", w, cx));
        } else if self.voice.session.as_ref().is_some_and(|s| s.held) {
            self.stop_voice(cx);
        }
    }
    fn stop_voice(&mut self, cx: &mut Cx) {
        if let Some(s) = &mut self.voice.session
            && s.preview.recording()
        {
            s.preview.transcribing();
            s.job.stop();
            cx.notify();
        }
    }
    pub(crate) fn toggle_voice(&mut self, k: Key, held: bool, w: &mut Window, cx: &mut Cx) {
        if self.voice.active() == Some(k) {
            self.stop_voice(cx);
            return;
        }
        if self.current != k {
            self.activate(k, None, w, cx);
            if self.current != k {
                return;
            }
        }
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
        let Some(editor) = self.chats.get(&k).and_then(|c| c.composer.editor.clone()) else {
            return;
        };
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
        self.voice.notice = None;
        let id = self.voice.serial;
        self.voice.session = Some(Session {
            key: k,
            held,
            conversation: self.chats[&k].session.info.id.clone(),
            original: editor.read(cx).value().to_string(),
            selection: editor.read(cx).selected_range(),
            editor,
            job,
            correction: None,
            preview: VoicePreview::new(self.demo),
        });
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            while let Ok(event) = events.recv().await {
                if view
                    .update_in(cx, |s, w, cx| s.voice_event(id, event, w, cx))
                    .ok()
                    != Some(true)
                {
                    return;
                }
            }
            let _ = view.update_in(cx, |s, _, cx| {
                if s.voice.serial == id {
                    s.cancel_voice();
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn voice_event(&mut self, id: u64, event: Event, w: &mut Window, cx: &mut Cx) -> bool {
        if self.voice.serial != id {
            return false;
        }
        let Some(session) = self.voice.session.as_ref() else {
            return false;
        };
        if !self.voice_editor_valid(session, w, cx) {
            self.cancel_voice();
            cx.notify();
            return false;
        }
        let session = self.voice.session.as_mut().unwrap();
        match event {
            Event::Level(level) if session.preview.recording() => session.preview.level(level),
            Event::Partial(text) if session.preview.recording() => session.preview.partial(text),
            Event::Transcribing => session.preview.transcribing(),
            Event::Error(error) => {
                self.cancel_voice();
                self.error = Some(error);
                cx.notify();
                return false;
            }
            Event::Final(text) => {
                self.correct_voice(id, text, w, cx);
                return false;
            }
            _ => return true,
        }
        cx.notify();
        true
    }
    fn correct_voice(&mut self, id: u64, raw: String, w: &mut Window, cx: &mut Cx) {
        let deadline = Instant::now() + correction::DEADLINE;
        let session = self.voice.session.as_ref().unwrap();
        let config = self.voice.settings(cx);
        if raw.trim().is_empty()
            || !config.correction.enabled
            || self.remote_workspace(session.key).is_some()
        {
            self.finish_voice(id, raw, None, w, cx);
            return;
        }
        let Some(worker) = self.voice.correction_worker.as_ref() else {
            self.finish_voice(id, raw, None, w, cx);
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
            utterance: raw.clone(),
            draft,
            vocabulary: config.vocabulary,
            rules: config.correction.rules,
        };
        let result = match worker.correct(request, history, deadline) {
            Ok(result) => result,
            Err(error) => {
                self.finish_voice(id, raw, Some(error), w, cx);
                return;
            }
        };
        let session = self.voice.session.as_mut().unwrap();
        session.preview.correcting();
        session.correction = Some(cx.spawn_in(w, async move |view, cx| {
            let result = correction_reply(
                result,
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now())),
            )
            .await;
            let _ = view.update_in(cx, |s, w, cx| match result {
                Ok(text) => s.finish_voice(id, text, None, w, cx),
                Err(error) => s.finish_voice(id, raw, Some(error), w, cx),
            });
        }));
        cx.notify();
    }
    fn finish_voice(
        &mut self,
        id: u64,
        text: String,
        failed: Option<CorrectionError>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.voice.serial != id {
            return;
        }
        let Some(session) = self.voice.session.take() else {
            return;
        };
        cx.notify();
        if text.trim().is_empty() || !self.voice_editor_valid(&session, w, cx) {
            return;
        }
        session
            .editor
            .update(cx, |editor, cx| editor.replace(text, w, cx));
        if let Some(error) = failed {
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
            self.voice.notice = Some((session.key, label));
            cx.spawn_in(w, async move |view, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let _ = view.update_in(cx, |s, _, cx| {
                    if s.voice.serial == id {
                        s.voice.notice = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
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
                .tooltip(e_desktop::components::tooltip(hint))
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
