use super::*;
use crate::voice::{Config, Event, Job};
use std::{ops::Range, path::PathBuf};
use yummy_gpui::kit::component::input::{InputState, TextareaState};

pub(crate) struct Dictation {
    pub config: Config,
    pub fields: [Entity<InputState>; 4],
    pub dir: PathBuf,
    pub download: Option<(&'static str, Job, u64)>,
    pub message: Option<String>,
    serial: u64,
    space: Option<(Key, Instant)>,
    session: Option<Session>,
}
struct Session {
    key: Key,
    held: bool,
    editor: Entity<TextareaState>,
    original: String,
    selection: Range<usize>,
    job: Job,
    raw: Option<String>,
    preview: String,
    start: Instant,
    wave: String,
    stopped: bool,
}
impl Dictation {
    pub fn new(config: Config, dir: PathBuf, w: &mut Window, cx: &mut Cx) -> Self {
        let fields = [
            &config.endpoint,
            &config.cloud_model,
            &config.key_env,
            &config.vocabulary,
        ]
        .map(|value| cx.new(|cx| InputState::new(w, cx).default_value(value.clone())));
        Self {
            config,
            fields,
            dir,
            download: None,
            message: None,
            serial: 0,
            space: None,
            session: None,
        }
    }
    pub fn settings(&self, cx: &App) -> Config {
        let [endpoint, cloud_model, key_env, vocabulary] = self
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
            ..self.config.clone()
        }
    }
    pub fn space_pending(&self) -> bool {
        self.space.is_some()
    }
    pub fn active(&self) -> Option<Key> {
        self.session.as_ref().map(|s| s.key)
    }
}

impl Desktop {
    pub(crate) fn cancel_voice(&mut self) {
        self.voice.space = None;
        if let Some(session) = self.voice.session.take()
            && let Some(chat) = self.chats.get_mut(&session.key)
        {
            chat.voice_preview = None;
        }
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
            || self.demo
            || !self.voice.config.hold_space
            || self.menu.is_some()
            || self.viewer.is_some()
            || self.voice.session.is_some()
        {
            return false;
        }
        let k = self.current;
        let Some(editor) = self.chats.get(&k).and_then(|c| c.editor.clone()) else {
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
            && let Some(editor) = self.chats.get(&k).and_then(|c| c.editor.clone())
            && editor.read(cx).focus_handle(cx).is_focused(w)
        {
            editor.update(cx, |ed, cx| ed.replace(" ", w, cx));
        } else if self.voice.session.as_ref().is_some_and(|s| s.held) {
            self.stop_voice(cx);
        }
    }
    fn stop_voice(&mut self, cx: &mut Cx) {
        if let Some(s) = &mut self.voice.session
            && !s.stopped
        {
            s.stopped = true;
            s.job.stop();
            self.preview_voice(tr("正在识别…", "Transcribing…").into());
            cx.notify();
        }
    }
    fn preview_voice(&mut self, label: String) {
        if let Some(k) = self.voice.active()
            && let Some(c) = self.chats.get_mut(&k)
        {
            c.voice_preview = Some(label);
        }
    }
    pub(crate) fn toggle_voice(&mut self, k: Key, held: bool, w: &mut Window, cx: &mut Cx) {
        if self.voice.session.is_some() {
            self.stop_voice(cx);
            return;
        }
        let config = self.voice.settings(cx);
        if self.demo || !config.ready(&self.voice.dir) {
            self.popup(Menu::Settings, w, cx);
            self.menu_index = 4;
            self.voice.message = Some(
                if self.demo {
                    tr("演示模式禁用录音", "Recording is disabled in demo mode")
                } else if config.cloud {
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
        let Some(editor) = self.chats.get(&k).and_then(|c| c.editor.clone()) else {
            return;
        };
        if editor.update(cx, |ed, cx| ed.marked_text_range(w, cx).is_some()) {
            return;
        }
        cx.focus_view(&editor, w);
        let job = Job::record(config, self.voice.dir.clone());
        let events = job.events.clone();
        self.voice.serial += 1;
        let id = self.voice.serial;
        self.voice.session = Some(Session {
            key: k,
            held,
            original: editor.read(cx).value().to_string(),
            selection: editor.read(cx).selected_range(),
            editor,
            job,
            raw: None,
            preview: String::new(),
            start: Instant::now(),
            wave: String::new(),
            stopped: false,
        });
        self.preview_voice(tr("正在开启麦克风…", "Starting microphone…").into());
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
        let Some(session) = self.voice.session.as_mut() else {
            return false;
        };
        let k = session.key;
        if !session.editor.read(cx).focus_handle(cx).is_focused(w) || !w.is_window_active() {
            self.cancel_voice();
            cx.notify();
            return false;
        }
        let label = match event {
            Event::Level(level) if !session.stopped => {
                if session.wave.chars().count() >= 12 {
                    session.wave.remove(0);
                }
                session
                    .wave
                    .push(['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][(level * 7.) as usize]);
                let sec = session.start.elapsed().as_secs();
                format!(
                    "● {:02}:{:02}  {}  {}",
                    sec / 60,
                    sec % 60,
                    session.wave,
                    session.preview
                )
            }
            Event::Partial(text) => {
                session.preview = text;
                return true;
            }
            Event::Transcribing => {
                session.stopped = true;
                tr("正在识别…", "Transcribing…").into()
            }
            Event::Error(error) => {
                self.cancel_voice();
                self.error = Some(error);
                cx.notify();
                return false;
            }
            Event::Final(text) => {
                session.raw = Some(text.clone());
                if self.voice.config.refine && self.dispatch(Command::Refine(k, id, text)) {
                    self.preview_voice(tr("正在润色…", "Refining…").into());
                    cx.notify();
                    cx.spawn_in(w, async move |view, cx| {
                        cx.background_executor()
                            .timer(Duration::from_secs(11))
                            .await;
                        let _ = view.update_in(cx, |s, w, cx| s.refined(k, id, None, w, cx));
                    })
                    .detach();
                } else {
                    self.refined(k, id, None, w, cx);
                }
                return false;
            }
            _ => return true,
        };
        self.preview_voice(label);
        cx.notify();
        true
    }
    pub(crate) fn refined(
        &mut self,
        k: Key,
        id: u64,
        text: Option<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.voice.serial != id || self.voice.active() != Some(k) {
            return;
        }
        let Some(session) = self.voice.session.take() else {
            return;
        };
        let Some(c) = self.chats.get_mut(&k) else {
            return;
        };
        c.voice_preview = None;
        cx.notify();
        let Some(raw) = session.raw else { return };
        if c.editor.as_ref() != Some(&session.editor)
            || !session.editor.read(cx).focus_handle(cx).is_focused(w)
        {
            return;
        }
        session.editor.update(cx, |editor, cx| {
            if editor.value().as_ref() == session.original
                && editor.selected_range() == session.selection
                && editor.marked_text_range(w, cx).is_none()
            {
                editor.replace(text.unwrap_or(raw), w, cx);
            }
        });
    }
    pub(crate) fn download_voice(
        &mut self,
        model: &'static crate::voice::Model,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if self.voice.download.is_some() || self.demo {
            return;
        }
        self.voice.message = None;
        let job = model.download(self.voice.dir.clone());
        let events = job.events.clone();
        self.voice.download = Some((model.id, job, 0));
        cx.spawn_in(w, async move |view, cx| {
            while let Ok(event) = events.recv().await {
                if view
                    .update_in(cx, |s, _, cx| {
                        let Some((_, job, progress)) = s.voice.download.as_mut() else {
                            return false;
                        };
                        if !job.events.same_channel(&events) {
                            return false;
                        }
                        cx.notify();
                        match event {
                            Event::Progress(n) => {
                                *progress = n;
                                return true;
                            }
                            Event::Installed(id) => s.voice.config.model = id.into(),
                            Event::Error(error) => s.voice.message = Some(error),
                            _ => {}
                        }
                        s.voice.download = None;
                        false
                    })
                    .ok()
                    != Some(true)
                {
                    return;
                }
            }
        })
        .detach();
    }
}
