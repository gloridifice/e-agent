use crate::port::transcript::{Anchor, Applied, Index};
use crate::{
    layout::{Id, Layout, Rect},
    motion::Transition,
    notifications::{Kind, Level, Notification, Source},
    port::{Command, Commands, Event, Events, Item, Key, Session, Status, TranscriptOrigin},
    settings::{Preview, Reminders, Saved, Settlement},
    ui::{Drag, Menu},
};
use e_runtime::{prompt_queue::PromptDelivery, shared_session::Route};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    time::{Duration, Instant},
};
use yummy_gpui::kit::{
    component::input::{InputEvent, InputState, TextareaState},
    *,
};

pub(crate) mod actions;
pub(crate) mod alerts;
mod bots;
mod notifications;
mod outbox;
mod projects;
mod read_time;
mod remote;
mod setup;
use crate::attachments;
use crate::i18n::{Language, tr};
pub(crate) use setup::Setup;

pub struct QueueEdit {
    pub target: std::sync::Arc<crate::port::Queued>,
    pub editor: Entity<TextareaState>,
    pub saving: bool,
    pub error: Option<String>,
}

mod chat;
mod panels;
pub use chat::Chat;
use chat::Checkpoint;
pub(crate) use chat::Takeover;
pub(crate) use panels::{MovablePanel, PanelArea, PanelPlace, PanelTab};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatClose {
    Close,
    Dismiss,
    Replace,
}

fn hidden_timestamp(latest: Option<i64>) -> i64 {
    let now = chrono::Utc::now().timestamp_millis();
    latest.map_or(now, |at| now.max(at.saturating_add(1)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowAction {
    Stop,
    ForceEnd,
    Hide,
    Delete,
}

pub struct Desktop {
    pub(crate) remote: HashMap<e_client::directory::WorkspaceKey, remote::RemoteProject>,
    remote_visibility: crate::settings::Visibility,
    reminders: Reminders,
    pub(crate) bot_unread: HashMap<String, crate::settings::BotUnread>,
    pub(crate) devices: crate::ui::DeviceState,
    pub drafts: Option<crate::drafts::Drafts>,
    pub voice: crate::ui::Dictation,
    pub shell: crate::shell::Editor,
    pub selection_owner: Option<base::TextSelectionScopeId>,
    pub selecting_text: bool,
    pub demo: bool,
    pub(crate) install_source: crate::installation::Source,
    pub(crate) manual_check: crate::releases::ManualCheck,
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) update: crate::update::UpdateUi,
    pub commands: Commands,
    pub(crate) activity: e_client::activity::View,
    pub(crate) alerts: alerts::Alerts,
    pub(crate) bots: std::rc::Rc<e_runtime::bot::Snapshot>,
    pub(crate) bot_ui: crate::ui::BotUi,
    pub models: Vec<Route>,
    pub discovery: HashMap<e_runtime::BackendId, crate::port::Discovery>,
    pub usage: crate::ui::Usage,
    pub statistics: Option<crate::ui::Statistics>,
    pub picker: crate::ui::ModelPicker,
    pub picker_buttons: Vec<(Menu, Bounds<Pixels>)>,
    pub(crate) composer_activity: crate::ui::ComposerActivity,
    pub startup: Option<Route>,
    pub marks: Vec<(char, Route)>,
    pub language: Language,
    pub(crate) setup: Option<Setup>,
    pub(crate) memory_sheet: Option<crate::ui::project_memory::Sheet>,
    pub(crate) project_memory: crate::ui::project_memory::Setting,
    pub paste_file_bytes: usize,
    pub permission_level: Option<e_runtime::PermissionLevel>,
    pub prompts: crate::prompts::Editor,
    pub paste_limit: Entity<InputState>,
    pub shortcuts: crate::shortcuts::Shortcuts,
    pub(crate) composer_hints: [SharedString; 2],
    pub shortcut_menu: Option<crate::ui::ShortcutMenu>,
    pub key_filter: Entity<InputState>,
    pub(crate) settings_view: crate::ui::SettingsView,
    pub pressed: HashSet<String>,
    pub(crate) navigation: Option<crate::ui::Navigation>,
    pub(crate) paging: Option<crate::ui::Paging>,
    _keys: Subscription,
    pub preview_focus: Option<Key>,
    pub fonts: [Entity<crate::ui::FontPicker>; 4],
    pub zoom_delta: f32,
    pub attachment_style: crate::settings::AttachmentStyle,
    pub card_images: crate::ui::CardImages,
    pub attachment_peek: crate::ui::AttachmentPeek,
    pub citations: crate::ui::citations::CitationUi,
    pub viewer: Option<crate::ui::Viewer>,
    receipts: attachments::Receipts,
    settings_path: PathBuf,
    pub efforts: Vec<(Route, Vec<String>)>,
    pub layout: Layout,
    pub chats: BTreeMap<Key, Chat>,
    pub(crate) panels: BTreeMap<Key, MovablePanel>,
    pub(crate) actions: actions::WorkspaceActions,
    recent_chats: Vec<Key>,
    terminal_count: usize,
    pub(crate) menu_terminal_focus: Option<Key>,
    pub projects: Vec<PathBuf>,
    pub ordered_groups: HashSet<PathBuf>,
    pub branches: crate::ui::Branches,
    pub hidden_projects: HashMap<PathBuf, Option<i64>>,
    pub(crate) deleting_project: Option<PathBuf>,
    pub(crate) deleting_session: Option<Key>,
    pub(crate) project_history: crate::ui::ProjectHistory,
    pub temporary_root: Option<PathBuf>,
    deleting_temporary: HashSet<Key>,
    pub collapsed: HashSet<PathBuf>,
    pub aliases: HashMap<String, String>,
    pub current: Key,
    pub search: Entity<InputState>,
    pub rename: Entity<InputState>,
    pub menu: Option<(Menu, Point<Pixels>)>,
    pub context_menu: Option<crate::ui::ContextMenu>,
    pub context_origin: Option<FocusHandle>,
    pub menu_index: usize,
    pub menu_project: Option<PathBuf>,
    pub drag: Option<Drag>,
    pub(crate) toasts: crate::notifications::Queue,
    notice_wake: Option<(Instant, Task<()>)>,
    pub(crate) paste_limit_dirty: bool,
    pub(crate) paste_limit_error: Option<&'static str>,
    pub message_clock: crate::content::AnimationClock,
    pub elapsed_tick: Option<Task<()>>,
    pub bounds: HashMap<Id, Transition<Rect>>,
    pub tab_motion: crate::ui::TabMotion,
    pub completion: crate::ui::Completion,
    pub spacing: HashMap<Key, Transition<f32>>,
    pub hint: Option<Transition<Rect>>,
    pub heights: HashMap<crate::ui::ProjectKey, Transition<f32>>,
    pub tab_scroll: HashMap<Id, ScrollHandle>,
    pub project_scroll: ScrollHandle,
    pub viewport: Rect,
    pub history: Vec<Key>,
    pub position: usize,
    pub opened_menu: Instant,
    pub system_reduced: bool,
    pub reduced: bool,
    pub show_key_hints: bool,
    pub mask_sensitive_previews: bool,
    pub compact_tool_calls: bool,
    pub show_activity_icons: bool,
    pub edit_overview: bool,
    pub align_chat_with_sidebar: bool,
    pub focus: FocusHandle,
    default_dir: PathBuf,
    next: Key,
    initial: Option<Saved>,
    pub(crate) loaded: bool,
    statuses: HashMap<String, Status>,
}

pub struct Startup {
    pub initial: Option<Saved>,
    pub demo: bool,
    pub commands: Commands,
    pub events: Events,
    pub statuses: HashMap<String, Status>,
    pub cwd: PathBuf,
    pub path: PathBuf,
}

impl Desktop {
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn update_restart_blocker(&self, cx: &App) -> Option<&'static str> {
        if !self.loaded
            || self.setup.is_some()
            || self.deleting_project.is_some()
            || self.deleting_session.is_some()
            || !self.deleting_temporary.is_empty()
        {
            return Some(tr(
                "请先完成当前操作。",
                "Finish the current Desktop operation first.",
            ));
        }
        if self.actions.busy() {
            return Some(tr(
                "请先停止工作区任务。",
                "Stop running workspace actions first.",
            ));
        }
        if !self.panels.is_empty() {
            return Some(tr(
                "请先关闭终端面板。",
                "Close Desktop terminal panels first.",
            ));
        }
        if self.chats.iter().any(|(&key, chat)| {
            chat.busy()
                || chat.session.recovery.blocks_update_restart()
                || chat.session.stopping
                || chat.session.input_mode.compacting()
                || matches!(chat.session.takeover, Takeover::Pending)
                || chat.composer.queue_edit.is_some()
                || !chat.composer.attachments.imports.is_empty()
                || self.voice.active(key)
                || self.composer_activity.is_composing(key)
        }) {
            return Some(tr(
                "请先等会话工作结束，并处理待确认项或正在编辑的输入。",
                "Wait for conversation work to finish and resolve pending decisions or input edits.",
            ));
        }
        if self.chats.values().any(|chat| {
            chat.composer.has_draft(cx)
                && (self.drafts.is_none()
                    || chat.remote.is_some()
                    || !chat.session.recoverable
                    || chat.composer.attachments.files.values().any(|file| {
                        !file
                            .as_deref()
                            .is_some_and(crate::drafts::checkpointable_file)
                    }))
        }) {
            return Some(tr(
                "部分草稿无法在重启后恢复，请先另行保存。",
                "Some drafts cannot be recovered after restart. Save them elsewhere first.",
            ));
        }
        None
    }

    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn checkpoint_update_restart(&self, cx: &App) -> anyhow::Result<()> {
        if let Some(drafts) = &self.drafts {
            for (&key, chat) in &self.chats {
                if chat.composer.has_draft(cx) {
                    let id = &chat.session.info.id;
                    chat.composer
                        .checkpoint(drafts, id, self.voice_at_exit(key), cx);
                    anyhow::ensure!(
                        chat.composer.checkpoint.get() == Checkpoint::Stored
                            && drafts
                                .flush(id)
                                .is_some_and(|reply| matches!(reply.blocking_recv(), Ok(true))),
                        "{}",
                        tr("无法保存会话草稿。", "Could not save conversation draft.")
                    );
                }
            }
        }
        self.snapshot(cx).save(&self.settings_path)
    }

    pub fn set_compact_tool_calls(&mut self, compact: bool, w: &Window) {
        if self.compact_tool_calls == compact {
            return;
        }
        self.compact_tool_calls = compact;
        for chat in self.chats.values_mut() {
            if chat.remote.is_none()
                && self
                    .bots
                    .profiles
                    .iter()
                    .any(|p| p.id == chat.session.info.id)
            {
                continue;
            }
            let anchor = chat.anchor();
            chat.transcript.expanded.clear();
            chat.motion.fold_motion = None;
            chat.gallery.heights.clear();
            chat.gallery.dirty = true;
            chat.update_rows(0, anchor, false, w.viewport_size().height, compact, false);
        }
    }

    pub fn new(
        start: Startup,
        fonts: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Startup {
            mut initial,
            demo,
            commands,
            events,
            statuses,
            cwd,
            path,
        } = start;
        let receipts = initial
            .as_mut()
            .map(|s| std::mem::take(&mut s.attachment_receipts))
            .unwrap_or_default();
        let attachment_style = initial
            .as_ref()
            .map(|s| s.attachment_style)
            .unwrap_or_default();
        let paste_limit = cx.new(|cx| InputState::new(window, cx).default_value("4096"));
        cx.subscribe(&paste_limit, |this, _, event, cx| match event {
            InputEvent::Blur => this.apply_paste_limit(cx),
            InputEvent::Change => {
                this.paste_limit_dirty = true;
                if this.paste_limit_error.take().is_some() {
                    cx.notify();
                }
            }
            _ => {}
        })
        .detach();
        let language = initial.as_ref().map(|s| s.language).unwrap_or_default();
        language.activate();
        let key_path = if demo {
            Some(path.with_file_name("desktop-demo-key_mapping.toml"))
        } else {
            crate::settings::config_dir().map(|dir| dir.join("key_mapping.toml"))
        };
        let shortcuts = crate::shortcuts::Shortcuts::new(key_path);
        let settings_view = crate::ui::SettingsView::new(window, cx);
        let key_filter = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&key_filter, |_, _, ev, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        if demo {
            window.set_window_title(tr("e Desktop · 模拟数据", "e Desktop · Demo"));
        }
        let system_reduced = cx.reduce_motion();
        let reduced = initial.as_ref().is_some_and(|s| s.reduced);
        let edit_overview = initial.as_ref().is_some_and(|s| s.edit_overview);
        crate::live::set_edit_overview(edit_overview);
        cx.set_reduce_motion(system_reduced || reduced);
        let search = cx.new(|cx| InputState::new(window, cx));
        let rename = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&search, window, |this, _, ev, w, cx| match ev {
            InputEvent::Change => {
                this.search_remote(cx);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                let q = this.search.read(cx).value();
                let key = this.chats.keys().copied().find(|k| this.matches(*k, &q));
                if let Some(k) = key {
                    this.open_sidebar_session(k, w, cx);
                }
            }
            _ => {}
        })
        .detach();
        cx.subscribe_in(&rename, window, |this, _, ev, w, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.apply_name(w, cx),
            _ => {}
        })
        .detach();
        cx.observe_window_activation(window, |s, w, cx| {
            if w.is_window_active() {
                s.branches.invalidate();
                s.clear_viewed_alert();
            } else {
                s.cancel();
                s.cancel_image_drag();
                s.voice.disarm_space();
                s.voice.clear_key(w, cx);
                s.pressed.clear();
                s.navigation = None;
                s.shortcuts.capture = None;
                s.shortcut_menu = None;
                if s.setup.is_none()
                    && s.statistics.is_none()
                    && !matches!(s.menu, Some((Menu::Bot, _)))
                {
                    s.menu = None;
                    s.menu_terminal_focus = None;
                }
                s.context_menu = None;
                s.context_origin = None;
            }
            cx.notify();
        })
        .detach();
        cx.on_release(move |s, cx| {
            if let Some(drafts) = s.drafts.take() {
                for (key, chat) in &s.chats {
                    if chat.remote.is_none()
                        && !s.deleting_temporary.contains(key)
                        && s.deleting_session != Some(*key)
                    {
                        chat.composer.checkpoint(
                            &drafts,
                            &chat.session.info.id,
                            s.voice_at_exit(*key),
                            cx,
                        );
                    }
                }
            }
            if s.loaded
                && !s.setup.as_ref().is_some_and(|setup| setup.first)
                && let Err(e) = s.snapshot(cx).save(&s.settings_path)
            {
                eprintln!(
                    "{}: {e}",
                    tr("无法保存桌面布局", "Could not save desktop layout")
                );
            }
        })
        .detach();
        // Let the overlay handle Tab before GPUI's window focus traversal.
        cx.bind_keys(
            ["tab", "shift-tab"].map(|key| KeyBinding::new(key, NoAction, Some("DesktopPicker"))),
        );
        // Bound textarea actions run before GPUI's key-down capture phase.
        let listener = cx.listener(Self::shortcut_key);
        let keys = cx.intercept_keystrokes(listener);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.spawn_in(window, async move |view, cx| {
            let mut terminal_diagnostic = false;
            while let Ok(event) = events.recv().await {
                if view
                    .update_in(cx, |this, w, cx| {
                        for event in std::iter::once(event)
                            .chain((0..24).map_while(|_| events.try_recv().ok()))
                        {
                            terminal_diagnostic |=
                                matches!(&event, Event::Notification(n) if n.kind == Kind::Startup);
                            this.receive(event, w, cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            if terminal_diagnostic {
                return;
            }
            let _ = view.update(cx, |this, cx| {
                let message = tr(
                    "服务连接已关闭，请重新启动客户端",
                    "Service disconnected. Restart the client.",
                );
                this.report(Notification::new(
                    Source::Local,
                    Kind::Startup,
                    Level::Error,
                    None,
                    message,
                ));
                cx.notify();
            });
        })
        .detach();
        let mut this = Self {
            drafts: None,
            remote: Default::default(),
            remote_visibility: Default::default(),
            reminders: Default::default(),
            bot_unread: Default::default(),
            devices: Default::default(),
            demo,
            install_source: crate::installation::Source::detect(),
            manual_check: Default::default(),
            #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
            update: Default::default(),
            commands,
            activity: Default::default(),
            alerts: alerts::Alerts::new(
                initial.as_ref().map(|s| s.alerts).unwrap_or_default(),
                window,
                cx,
            ),
            bots: Default::default(),
            bot_ui: Default::default(),
            models: vec![],
            discovery: HashMap::new(),
            usage: Default::default(),
            statistics: None,
            picker: Default::default(),
            picker_buttons: Vec::new(),
            composer_activity: Default::default(),
            startup: None,
            marks: vec![],
            shell: crate::shell::Editor::new(
                initial
                    .as_ref()
                    .map(|s| s.terminal.clone())
                    .unwrap_or_default(),
                window,
                cx,
            ),
            voice: crate::ui::Dictation::new(
                initial
                    .as_ref()
                    .map(|s| s.voice.clone())
                    .unwrap_or_default(),
                path.with_file_name("voice-models"),
                demo,
                window,
                cx,
            ),
            settings_path: path,
            paste_file_bytes: 4096,
            memory_sheet: None,
            project_memory: Default::default(),
            permission_level: None,
            prompts: crate::prompts::Editor::new(window, cx),
            attachment_style,
            card_images: Default::default(),
            attachment_peek: Default::default(),
            citations: Default::default(),
            paste_limit,
            key_filter,
            settings_view,
            shortcut_menu: None,
            pressed: Default::default(),
            navigation: None,
            paging: None,
            _keys: keys,
            preview_focus: None,
            selection_owner: None,
            selecting_text: false,
            composer_hints: shortcuts.composer_hints(),
            shortcuts,
            fonts: Self::font_pickers(fonts, window, cx),
            zoom_delta: 0.,
            receipts,
            viewer: None,
            language,
            setup: None,
            efforts: vec![],
            layout: Layout::new(vec![]),
            chats: BTreeMap::new(),
            panels: BTreeMap::new(),
            actions: Default::default(),
            recent_chats: Vec::new(),
            terminal_count: 0,
            menu_terminal_focus: None,
            projects: vec![],
            ordered_groups: HashSet::new(),
            branches: Default::default(),
            hidden_projects: HashMap::new(),
            deleting_project: None,
            deleting_session: None,
            project_history: crate::ui::ProjectHistory::new(window, cx),
            temporary_root: initial.as_ref().and_then(|s| s.temporary_root.clone()),
            deleting_temporary: HashSet::new(),
            collapsed: HashSet::new(),
            aliases: HashMap::new(),
            current: 0,
            search,
            rename,
            menu: None,
            context_menu: None,
            context_origin: None,
            menu_index: 0,
            menu_project: None,
            drag: None,
            toasts: Default::default(),
            notice_wake: None,
            paste_limit_dirty: false,
            paste_limit_error: None,
            message_clock: Default::default(),
            elapsed_tick: None,
            bounds: HashMap::new(),
            tab_motion: Default::default(),
            completion: crate::ui::Completion::new(cx),
            spacing: HashMap::new(),
            hint: None,
            heights: HashMap::new(),
            tab_scroll: HashMap::new(),
            project_scroll: ScrollHandle::new(),
            viewport: Rect::default(),
            history: vec![],
            position: 0,
            opened_menu: Instant::now(),
            system_reduced,
            reduced,
            show_key_hints: initial.as_ref().is_none_or(|s| s.show_key_hints),
            mask_sensitive_previews: initial.as_ref().is_none_or(|s| s.mask_sensitive_previews),
            compact_tool_calls: initial.as_ref().is_some_and(|s| s.compact_tool_calls),
            show_activity_icons: initial.as_ref().is_some_and(|s| s.show_activity_icons),
            edit_overview,
            align_chat_with_sidebar: initial.as_ref().is_none_or(|s| s.align_chat_with_sidebar),
            focus,
            default_dir: cwd,
            next: 1,
            initial,
            loaded: false,
            statuses,
        };
        if let Some(error) = this.shortcuts.error.clone() {
            this.local_error(error);
        }
        this.dispatch(Command::List);
        this
    }
    pub fn change_language(&mut self, language: Language, w: &mut Window, cx: &mut Context<Self>) {
        if self.language == language {
            return;
        }
        if self.loaded {
            let mut saved = self.snapshot(cx);
            saved.language = language;
            if let Err(e) = saved.save(&self.settings_path) {
                self.local_error(format!(
                    "{}: {e}",
                    tr("语言设置保存失败", "Cannot save language")
                ));
                self.menu = None;
                return;
            }
        }
        self.preview_language(language, w, cx);
    }
    pub(crate) fn preview_language(
        &mut self,
        language: Language,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.language = language;
        language.activate();
        if self.demo {
            w.set_window_title(tr("e Desktop · 模拟数据", "e Desktop · Demo"));
        }
        self.refresh_key_hints();
        cx.notify();
    }
    pub fn set_typography(&mut self, next: crate::typography::Typography, cx: &mut Context<Self>) {
        if &next == crate::typography::current(cx) {
            return;
        }
        next.apply(cx);
        for chat in self.chats.values() {
            if let Some(list) = &chat.viewport.list {
                list.remeasure();
            }
        }
        cx.notify();
    }
    pub fn change_theme(&mut self, preset: crate::theme::Preset, cx: &mut Context<Self>) {
        if crate::theme::selected(cx) == preset {
            return;
        }
        if self.loaded {
            let mut saved = self.snapshot(cx);
            saved.theme = preset;
            if let Err(e) = saved.save(&self.settings_path) {
                self.local_error(format!(
                    "{}: {e}",
                    tr("主题设置保存失败", "Cannot save theme")
                ));
                self.menu = None;
                return;
            }
        }
        crate::theme::apply(preset, cx);
    }
    pub(crate) fn save_lan_sharing(&mut self, sharing: crate::settings::LanSharing, cx: &App) {
        if self.demo || !self.loaded || self.devices.sharing.as_ref() == Some(&sharing) {
            return;
        }
        self.devices.sharing = Some(sharing);
        if let Err(e) = self.snapshot(cx).save(&self.settings_path) {
            self.local_error(format!(
                "{}: {e}",
                tr(
                    "无法保存局域网共享设置",
                    "Could not save LAN sharing settings"
                )
            ));
        }
    }
    fn snapshot(&self, cx: &App) -> Saved {
        let mut layout = self.layout.clone();
        for &key in self.panels.keys() {
            layout.close(key);
        }
        let mut tabs = HashMap::new();
        let mut preview = HashMap::new();
        let mut settled = HashMap::new();
        let mut hidden_at_ms = HashMap::new();
        let mut shown_bot_targets = HashSet::new();
        let mut ordered = HashMap::<_, Vec<_>>::new();
        for (&key, c) in &self.chats {
            if c.remote.is_some() || c.session.info.id.is_empty() {
                layout.close(key);
                continue;
            }
            let group = c.session.info.group();
            if self.ordered_groups.contains(group) {
                ordered.entry(group).or_default().push((
                    c.session.row_order.unwrap_or(key),
                    c.session.info.id.clone(),
                ));
            }
            if let Some(state) = c.session.settled {
                settled.insert(c.session.info.id.clone(), state);
                if state == Settlement::Hidden
                    && let Some(at) = c.session.hidden_at_ms
                {
                    hidden_at_ms.insert(c.session.info.id.clone(), at);
                }
            } else {
                if c.session.info.bot_created_ms.is_some() {
                    shown_bot_targets.insert(c.session.info.id.clone());
                }
                if self.is_open_chat(key) {
                    tabs.insert(key, c.session.info.id.clone());
                }
            }
            if c.preview.prefs != Preview::default() {
                preview.insert(c.session.info.id.clone(), c.preview.prefs);
            }
        }
        Saved {
            layout,
            tabs,
            settled,
            shown_bot_targets,
            hidden_at_ms,
            remote_visibility: self.remote_visibility.clone(),
            reminders: self.reminders.clone(),
            bot_unread: self.bot_unread.clone(),
            lan_sharing: self.devices.sharing.clone(),
            preview,
            projects: self.projects.clone(),
            session_order: ordered
                .into_iter()
                .map(|(path, mut rows)| {
                    rows.sort_unstable_by_key(|r| r.0);
                    (
                        path.to_owned(),
                        rows.into_iter().map(|(_, id)| id).collect(),
                    )
                })
                .collect(),
            temporary_root: self.temporary_root.clone(),
            alerts: self.alerts.preferences,
            hidden_projects: self.hidden_projects.keys().cloned().collect(),
            hidden_project_at_ms: self
                .hidden_projects
                .iter()
                .filter_map(|(path, at)| at.map(|at| (path.clone(), at)))
                .collect(),
            collapsed: self.collapsed.clone(),
            voice: self.voice.settings(cx),
            terminal: self.shell.config(cx),
            aliases: self.aliases.clone(),
            reduced: self.reduced,
            show_key_hints: self.show_key_hints,
            mask_sensitive_previews: self.mask_sensitive_previews,
            compact_tool_calls: self.compact_tool_calls,
            show_activity_icons: self.show_activity_icons,
            edit_overview: self.edit_overview,
            align_chat_with_sidebar: self.align_chat_with_sidebar,
            language: self
                .setup
                .as_ref()
                .map_or(self.language, |s| s.original_language),
            theme: self
                .setup
                .as_ref()
                .map_or_else(|| crate::theme::selected(cx), |s| s.original_theme),
            typography: crate::typography::current(cx).clone(),
            attachment_style: self.attachment_style,
            attachment_receipts: self.receipts.clone(),
        }
    }
    pub(crate) fn reminded(&self, chat: &Chat) -> bool {
        let id = &chat.session.info.id;
        if id.is_empty() {
            chat.reminder_before_attach
        } else {
            self.reminders.marked(chat.remote.as_ref(), id)
        }
    }

    pub(crate) fn set_reminder(&mut self, key: Key, marked: bool) {
        if let Some(chat) = self.chats.get_mut(&key) {
            chat.set_reminder(&mut self.reminders, marked);
        }
    }

    pub(crate) fn bot_profile(&self, k: Key) -> Option<&e_runtime::bot::Profile> {
        let chat = self.chats.get(&k)?;
        if chat.remote.is_some() {
            return None;
        }
        self.bots
            .profiles
            .iter()
            .find(|p| p.id == chat.session.info.id)
    }

    pub fn title(&self, key: Key) -> String {
        if let Some(profile) = self.bot_profile(key) {
            return profile.name.clone();
        }
        if let Some(panel) = self.panels.get(&key) {
            return panel.title().to_owned();
        }
        let Some(c) = self.chats.get(&key) else {
            return tr("项目", "Projects").into();
        };
        let info = &c.session.info;
        let t = if c.remote.is_some() {
            &info.title
        } else {
            self.aliases.get(&info.id).unwrap_or(&info.title)
        };
        if t.trim().is_empty() || t == e_agent_store::offline::DEFAULT_CONVERSATION_TITLE {
            tr("新会话", "New conversation").into()
        } else {
            t.lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(100)
                .collect()
        }
    }
    pub fn matches(&self, key: Key, q: &str) -> bool {
        let chat = &self.chats[&key];
        if let Some(profile) = self.bot_profile(key) {
            if profile.hidden || self.bot_group(profile).is_none() {
                return false;
            }
            if q.trim().is_empty() {
                return true;
            }
            let hay = format!("{} {}", profile.name, profile.root.display()).to_lowercase();
            return q
                .split_whitespace()
                .all(|word| hay.contains(&word.to_lowercase()));
        }
        let hay = if let Some(ws) = &chat.remote {
            if self
                .remote
                .get(ws)
                .is_some_and(|page| page.unverified.contains(&key))
            {
                return false;
            }
            let Some(project) = self
                .devices
                .data
                .projects
                .iter()
                .find(|p| &p.key == ws && self.online(p))
            else {
                return false;
            };
            if q.trim().is_empty() {
                return self
                    .remote
                    .get(ws)
                    .is_some_and(|p| p.expanded && !p.hidden.contains(&key));
            }
            format!(
                "{} {} {} {}",
                self.title(key),
                project.host,
                project.label,
                project.path.as_deref().unwrap_or_default()
            )
        } else {
            if q.trim().is_empty() {
                return chat.session.settled.is_none()
                    && !self.hidden_projects.contains_key(&chat.session.info.cwd);
            }
            format!("{} {}", self.title(key), chat.session.info.cwd.display())
        }
        .to_lowercase();
        q.split_whitespace()
            .all(|word| hay.contains(&word.to_lowercase()))
    }
    pub fn dispatch(&mut self, cmd: Command) -> bool {
        if matches!(&cmd, Command::Rename(k, _) | Command::SavePrompts(k, _) | Command::SetPermissionLevel(k, _) | Command::SetSessionPermission(k, _) | Command::Native(k, ..) if self.remote_workspace(*k).is_some())
        {
            return false;
        }
        let stop = match &cmd {
            Command::StopMain(k) | Command::StopAll(k) | Command::ForceEnd(k, _) => Some(*k),
            Command::Interrupt(k) => self
                .chats
                .get(k)
                .filter(|c| c.session.waiting.is_empty())
                .map(|_| *k),
            _ => None,
        };
        let decision = match &cmd {
            Command::Decide(key, ..) => Some(*key),
            _ => None,
        };
        if let Err(e) = self.commands.try_send(cmd) {
            let msg = format!("{}: {e}", tr("命令未发送", "Command not sent"));
            match e.into_inner() {
                Command::Send(..) | Command::RemoteSend(..) => (),
                Command::Btw(key, ..) | Command::Native(key, ..) => self.input_error(key, msg),
                Command::ApplySetup(..) => {
                    if let Some(setup) = &mut self.setup {
                        setup.error = Some(msg);
                    }
                }
                Command::Attach { .. } | Command::RemoteAttach { .. } | Command::Older(_) => {}
                Command::AnswerQuestions(key, nonce, _) | Command::CancelQuestions(key, nonce) => {
                    if let Some(panel) = self
                        .chats
                        .get_mut(&key)
                        .and_then(|chat| chat.questions.as_mut())
                    {
                        panel.failed(nonce, msg);
                    }
                }
                Command::Decide(key, ..) => {
                    if let Some(chat) = self.chats.get_mut(&key) {
                        chat.session.decision_error = Some(msg);
                    }
                }
                _ => self.local_error(msg),
            }
            false
        } else {
            if let Some(chat) = stop.and_then(|k| self.chats.get_mut(&k)) {
                chat.motion.read_time = None;
                chat.composer.outbox.cancel_buffered();
                chat.refresh_footer();
            }
            if let Some(key) = decision
                && let Some(chat) = self.chats.get_mut(&key)
            {
                chat.session.decision_error = None;
            }
            true
        }
    }
    fn insert(&mut self, key: Key, info: Session, prefs: Preview) {
        if !info.temporary
            && !self.projects.contains(&info.cwd)
            && !self.bots.profiles.iter().any(|p| p.id == info.id)
        {
            self.projects.push(info.cwd.clone());
        }
        let status = self.statuses.get(&info.id).copied().unwrap_or_default();
        let bot = self.bots.profiles.iter().any(|p| p.id == info.id);
        let mut chat = Chat::new(info, status, prefs);
        chat.panels.set_bot(bot, &mut chat.preview.prefs);
        self.chats.insert(key, chat);
    }
    fn list(&mut self, mut rows: Vec<Session>, w: &mut Window, cx: &mut Context<Self>) {
        self.include_bots(&mut rows);
        let first = !self.loaded;
        self.loaded = true;
        let saved = self.initial.take();
        if let Some(s) = &saved {
            self.layout = s.layout.clone();
            self.next = s.tabs.keys().max().copied().unwrap_or_default() + 1;
            self.collapsed = s.collapsed.clone();
            self.aliases = s.aliases.clone();
            self.projects = s.projects.clone();
            self.hidden_projects = s
                .hidden_projects
                .iter()
                .map(|path| (path.clone(), s.hidden_project_at_ms.get(path).copied()))
                .collect();
            self.remote_visibility = s.remote_visibility.clone();
            self.reminders = s.reminders.clone();
            self.bot_unread = s.bot_unread.clone();
            if !self.demo {
                self.devices.sharing = s.lan_sharing.clone();
            }
        }
        if first
            && saved.is_none()
            && !self.demo
            && !self.projects.contains(&self.default_dir)
            && !rows
                .iter()
                .any(|r| r.temporary && r.cwd == self.default_dir)
        {
            self.projects.insert(0, self.default_dir.clone());
        }
        let mut defaults = vec![];
        let mut known: HashMap<_, _> = self
            .chats
            .iter()
            .filter(|(_, c)| c.remote.is_none())
            .map(|(&key, c)| (c.session.info.id.clone(), key))
            .collect();
        for info in rows {
            if let Some(key) = known.get(&info.id) {
                if let Some(chat) = self.chats.get_mut(key) {
                    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                    {
                        chat.session.recoverable = true;
                    }
                    if !chat.session.connected {
                        chat.session.info.worktree_count = info.worktree_count;
                        chat.session.info.title = info.title;
                    }
                }
                continue;
            }
            let key = saved
                .as_ref()
                .and_then(|s| {
                    s.tabs
                        .iter()
                        .find(|(_, id)| **id == info.id)
                        .map(|(&k, _)| k)
                })
                .unwrap_or_else(|| self.alloc());
            let bot = self.bots.profiles.iter().any(|p| p.id == info.id);
            let prefs = saved
                .as_ref()
                .and_then(|s| s.preview.get(&info.id))
                .copied()
                .unwrap_or_default();
            let mut settlement = saved
                .as_ref()
                .and_then(|s| s.settled.get(&info.id))
                .filter(|_| !bot)
                .copied();
            let mut hidden_at_ms = (settlement == Some(Settlement::Hidden))
                .then(|| saved.as_ref()?.hidden_at_ms.get(&info.id).copied())
                .flatten();
            if !bot
                && settlement.is_none()
                && let Some(created) = info.bot_created_ms
                && !saved.as_ref().is_some_and(|s| {
                    s.tabs.contains_key(&key) || s.shown_bot_targets.contains(&info.id)
                })
            {
                settlement = Some(Settlement::Hidden);
                hidden_at_ms = Some(created);
            }
            known.insert(info.id.clone(), key);
            self.insert(key, info, prefs);
            let session = &mut self.chats.get_mut(&key).unwrap().session;
            session.settled = settlement;
            session.hidden_at_ms = hidden_at_ms;
            if settlement.is_none() {
                defaults.push(key);
            }
        }
        if !first {
            return;
        }
        if let Some(saved) = &saved
            && !saved.session_order.is_empty()
        {
            let mut ranks = HashMap::new();
            for (group, ids) in &saved.session_order {
                for id in ids {
                    if let Some(&key) = known.get(id)
                        && self.chats[&key].session.info.group() == group
                    {
                        let rank = ranks.len() as Key;
                        ranks.entry(key).or_insert(rank);
                        self.ordered_groups.insert(group.clone());
                    }
                }
            }
            // Restored open tabs may have low keys even when absent from the saved order.
            let mut next = ranks.len() as Key;
            for (&key, chat) in &mut self.chats {
                if self.ordered_groups.contains(chat.session.info.group()) {
                    chat.session.row_order = Some(ranks.get(&key).copied().unwrap_or_else(|| {
                        next += 1;
                        next
                    }));
                }
            }
        }
        if self.demo && saved.is_none() {
            self.layout = Layout::new(defaults.into_iter().take(2).collect());
        }
        let mut keys: Vec<_> = self
            .layout
            .docks()
            .into_iter()
            .flat_map(|d| {
                d.tabs
                    .iter()
                    .map(move |&k| (d.folded.is_some() || k != d.active, k))
            })
            .filter(|&(_, k)| k != 0)
            .collect();
        keys.sort_by_key(|&(background, _)| background);
        for (_, k) in keys {
            if self.chats.contains_key(&k) && !self.bot_profile(k).is_some_and(|p| p.hidden) {
                self.attach(k, true, w, cx);
            } else {
                self.layout.close(k);
            }
        }
        let watches: Vec<_> = self
            .chats
            .iter()
            .filter_map(|(&k, c)| (c.session.settled == Some(Settlement::Watching)).then_some(k))
            .collect();
        for k in watches {
            if self.can_open(cx) {
                self.attach(k, true, w, cx);
            } else {
                self.reveal(k);
            }
        }
        self.sync_current();
        if self.current == 0 {
            self.current = self
                .layout
                .docks()
                .iter()
                .flat_map(|d| d.tabs.iter())
                .copied()
                .find(|k| *k != 0)
                .unwrap_or_default();
        }
        if self.current == 0
            && self.setup.is_none()
            && !self.hidden_projects.contains_key(&self.default_dir)
            && saved
                .as_ref()
                .is_none_or(|s| !s.tabs.is_empty() && s.projects.contains(&self.default_dir))
        {
            self.create(self.default_dir.clone(), None, w, cx);
        } else if self.current != 0 {
            self.history.push(self.current);
            self.note_chat_focus(self.current);
        }
    }
    fn alloc(&mut self) -> Key {
        let key = self.next;
        self.next += 1;
        key
    }
    pub fn create(
        &mut self,
        cwd: PathBuf,
        preferred: Option<Id>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(route) = self.models.first().cloned() else {
            self.local_error(tr(
                "没有可用的 Agent，请在设置中启用",
                "No agents available. Enable an agent in Settings.",
            ));
            return;
        };
        self.create_with_route(cwd, preferred, route, w, cx);
    }
    pub fn new_from_tab(&mut self, k: Key, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(workspace) = self.remote_workspace(k).cloned() {
            return self.new_remote(&workspace, None, w, cx);
        }
        self.replace_chat(k, false, w, cx)
    }

    fn replace_chat(
        &mut self,
        k: Key,
        confirmed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_open_chat(k) {
            return false;
        }
        let chat = &self.chats[&k];
        let cwd = chat.session.info.cwd.clone();
        let target = self.startup.as_ref().unwrap_or_else(|| chat.route());
        let Some(target) = self
            .models
            .iter()
            .any(|r| r.backend == target.backend)
            .then_some(target)
            .or_else(|| self.models.first())
        else {
            self.input_error(
                k,
                tr(
                    "请先在设置中启用 Agent",
                    "Enable an agent in Settings first",
                ),
            );
            return false;
        };
        let route = self
            .models
            .iter()
            .find(|r| crate::port::same_model(r, target))
            .filter(|r| {
                self.startup.is_some()
                    || r.model
                        .as_ref()
                        .is_some_and(|m| m.reasoning_effort.is_some())
            })
            .unwrap_or(target)
            .clone();
        let Some(dock) = self
            .layout
            .docks()
            .into_iter()
            .find(|d| d.tabs.contains(&k))
            .map(|d| d.id)
        else {
            return false;
        };
        if chat.session.info.temporary
            || self.bot_profile(k).is_some()
            || self.voice.active(k)
            || !matches!(chat.session.status, Status::Idle | Status::Unread)
            || chat.session.decision.is_some()
            || chat.composer.submitting()
            || chat.composer.queue_edit.is_some()
            || !chat.session.connected
        {
            return self.create_with_route(cwd, Some(dock), route, w, cx);
        }
        if self.confirm_chat_panels(k, ChatClose::Replace, confirmed, w, cx)
            || self.project_busy(&cwd)
            || !self.dispatch(Command::Detach(k))
        {
            return false;
        }
        if let Some(drafts) = &self.drafts {
            let chat = &self.chats[&k];
            chat.composer
                .checkpoint(drafts, &chat.session.info.id, None, cx);
        }
        let next = self.fresh_chat(cwd, route);
        self.layout.replace_tab(k, next);
        self.spacing.remove(&k);
        self.mark_hidden(k);
        self.publish_visibility();
        self.retire(k);
        self.activate(next, Some(dock), w, cx);
        true
    }
    pub fn create_with_route(
        &mut self,
        cwd: PathBuf,
        preferred: Option<Id>,
        route: Route,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.models.iter().any(|r| r.backend == route.backend) {
            self.local_error(tr(
                "请先在设置中启用 Agent",
                "Enable the agent in Settings first",
            ));
            return false;
        }
        if self.project_busy(&cwd) || !self.can_open(cx) {
            return false;
        }
        if cwd.as_os_str().is_empty()
            || self
                .chats
                .values()
                .any(|c| c.session.info.temporary && cwd.starts_with(&c.session.info.cwd))
        {
            self.collapsed.remove(std::path::Path::new(""));
            return self.dispatch(Command::CreateTemporary(
                self.temporary_root.clone(),
                route,
                preferred,
            ));
        }
        let k = self.fresh_chat(cwd, route);
        self.activate(k, preferred, w, cx);
        true
    }
    fn fresh_chat(&mut self, cwd: PathBuf, route: Route) -> Key {
        self.hidden_projects.remove(&cwd);
        self.collapsed.remove(&cwd);
        let k = self.alloc();
        self.insert(
            k,
            Session {
                temporary: false,
                bot_created_ms: None,
                worktree_count: 0,
                id: String::new(),
                title: String::new(),
                cwd,
                route,
            },
            Preview::default(),
        );
        k
    }
    pub fn cwd(&self) -> PathBuf {
        if let Some(panel) = self.panels.get(&self.current) {
            return panel.cwd().to_owned();
        }
        self.chats
            .get(&self.current)
            .filter(|c| c.remote.is_none())
            .map_or_else(|| self.default_dir.clone(), |c| c.session.info.cwd.clone())
    }
    fn can_open(&mut self, cx: &App) -> bool {
        if !self.loaded {
            self.local_error(tr(
                "会话列表尚未就绪，请稍后刷新",
                "Conversation list not ready. Refresh later.",
            ));
            return false;
        }
        if self
            .chats
            .values()
            .filter(|c| c.composer.editor.is_some())
            .count()
            >= crate::port::MAX_OPEN_SESSIONS
        {
            let idle = self.chats.iter().find_map(|(&k, c)| {
                (!self.is_open_chat(k)
                    && !self.voice.active(k)
                    && c.session.connected
                    && (c.remote.is_none()
                        || (!c.session.stopping
                            && c.composer.queue_edit.is_none()
                            && c.composer.delivery_warning.is_none()))
                    && !c.busy()
                    && c.panels.instances.is_empty()
                    && c.composer.queue_edit.is_none()
                    && !self.deleting_temporary.contains(&k)
                    && !c.session.info.id.is_empty()
                    && c.composer.editor.is_some()
                    && !c.composer.has_draft(cx))
                .then_some(k)
            });
            if let Some(k) = idle
                && self.dispatch(Command::Detach(k))
            {
                self.retire(k);
                return true;
            }
            self.local_error(tr(
                "打开的会话过多，请先关闭其他会话",
                "Too many open conversations. Close one first.",
            ));
            return false;
        }
        true
    }
    fn attach(&mut self, key: Key, restore: bool, w: &mut Window, cx: &mut Context<Self>) {
        let edit = cx.new(|cx| {
            crate::ui::composer::token_editor(w, cx)
                .auto_grow(1, 7)
                .submit_on_enter(true)
        });
        let mut selection = (0..0, false);
        cx.observe_in(&edit, w, move |this, editor, w, cx| {
            let next = editor.update(cx, |state, cx| {
                (
                    state.selected_range(),
                    state.marked_text_range(w, cx).is_some(),
                )
            });
            if !next.1 {
                this.insert_voice(key, w, cx);
            }
            if next != selection {
                if next.1 != selection.1 {
                    this.composer_activity.composition(key, next.1, cx);
                }
                selection = next;
                this.refresh_completion(key, &editor, w, cx);
            }
        })
        .detach();
        cx.subscribe_in(&edit, w, move |this, editor, event, w, cx| {
            if matches!(event, InputEvent::Change | InputEvent::Blur)
                && let Some(chat) = this.chats.get_mut(&key)
            {
                chat.composer.input_history.navigation = Default::default();
            }
            match event {
                InputEvent::Change => {
                    if let Some(c) = this.chats.get_mut(&key) {
                        c.composer.cleared_send = false;
                        c.composer.edited();
                        this.composer_activity.edited(key, cx);
                    }
                    this.refresh_completion(key, editor, w, cx);
                }
                InputEvent::Blur => this.dismiss_completion(key, cx),
                _ => return,
            }
            this.insert_voice(key, w, cx);
            cx.notify();
        })
        .detach();
        let c = self.chats.get_mut(&key).unwrap();
        c.composer.editor = Some(edit.clone());
        c.session.connection_error = None;
        let id = c.session.info.id.clone();
        if c.remote.is_none()
            && let Some(reply) = self.drafts.as_ref().and_then(|drafts| drafts.load(&id))
        {
            c.composer.checkpoint.set(Checkpoint::Loading);
            let loading_editor = edit;
            cx.spawn_in(w, async move |view, cx| {
                let restored = reply.recv().await;
                let _ = view.update_in(cx, |this, w, cx| {
                    let Some(chat) = this.chats.get_mut(&key) else {
                        return;
                    };
                    let composer = &mut chat.composer;
                    if chat.session.info.id != id
                        || composer.editor.as_ref() != Some(&loading_editor)
                    {
                        return;
                    }
                    let untouched = composer.checkpoint.get() == Checkpoint::Loading
                        && !composer.submitting()
                        && !composer.has_draft(cx)
                        && !this.composer_activity.is_composing(key);
                    composer.checkpoint.set(Checkpoint::Protected);
                    match restored {
                        Ok(Ok(Some(draft))) if untouched => {
                            if !draft.missing
                                && (!draft.files.is_empty() || !draft.content.text().is_empty())
                            {
                                composer.checkpoint.set(Checkpoint::Stored);
                            }
                            for (id, file) in draft.files {
                                composer.attachments.next = id;
                                composer.attachments.files.insert(id, Some(file));
                            }
                            loading_editor.update(cx, |e, cx| e.set_value(draft.content, w, cx));
                            if draft.missing {
                                this.report(Notification::new(
                                    Source::Local,
                                    Kind::Draft,
                                    Level::Warning,
                                    Some(key),
                                    tr(
                                        "草稿中的部分附件未恢复，请重新添加。",
                                        "Some draft attachments were not restored. Add them again.",
                                    ),
                                ));
                            }
                        }
                        Ok(Ok(None)) => composer.checkpoint.set(Checkpoint::Empty),
                        _ => {
                            this.report(Notification::new(
                                Source::Local,
                                Kind::Draft,
                                Level::Error,
                                Some(key),
                                tr(
                                    "无法恢复私有草稿，原文件已保留。",
                                    "Cannot restore private draft. Original file kept.",
                                ),
                            ));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        self.connect(key, restore);
    }
    pub(crate) fn reconnect(&mut self, key: Key) {
        if let Some(chat) = self.chats.get_mut(&key)
            && chat.session.connection_error.take().is_some()
        {
            self.connect(key, false);
        }
    }
    fn connect(&mut self, key: Key, restore: bool) {
        let s = &self.chats[&key].session.info;
        let route = s.route.clone();
        let existing = (!s.id.is_empty()).then(|| s.id.clone());
        let new = existing.is_none();
        let cmd = if let Some(workspace) = self.remote_workspace(key) {
            Command::RemoteAttach {
                key,
                workspace: workspace.clone(),
                route,
                existing,
            }
        } else {
            Command::Attach {
                key,
                restore,
                bot: self.bot_profile(key).is_some(),
                cwd: s.cwd.clone(),
                route,
                existing,
            }
        };
        if self.dispatch(cmd) {
            self.chats.get_mut(&key).unwrap().session.opening_new = new;
        } else {
            let c = self.chats.get_mut(&key).unwrap();
            if c.session.settled.is_some() {
                c.composer.editor = None;
                c.session.settled = None;
            }
            c.session.connection_error = Some(
                tr(
                    "连接请求未发送，请重新打开会话",
                    "Connection request failed. Reopen this conversation.",
                )
                .into(),
            );
        }
    }
    pub(crate) fn open_sidebar_session(
        &mut self,
        key: Key,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(key, None, w, cx);
        if self.current == key
            && self.remote_workspace(key).is_some()
            && !self.search.read(cx).value().trim().is_empty()
        {
            self.restore_remote_result(key);
        }
    }
    pub fn activate(&mut self, key: Key, dock: Option<Id>, w: &mut Window, cx: &mut Context<Self>) {
        zone!("Session.Activate");
        if self.deleting_temporary.contains(&key)
            || self.bot_profile(key).is_some_and(|p| p.hidden)
            || self.deleting_session == Some(key)
            || matches!(self.panel_place(key), Some(PanelPlace::Conversation(_)))
        {
            return;
        }
        self.navigation = None;
        let destination = dock.or_else(|| {
            self.layout
                .docks()
                .into_iter()
                .find(|d| d.active != 0 && d.active == self.current && d.folded.is_none())
                .map(|d| d.id)
        });
        if self.panels.contains_key(&key) {
            self.current = key;
        } else if key != 0 {
            let Some(c) = self.chats.get(&key) else {
                return;
            };
            let attach = c.composer.editor.is_none();
            let restore = c.session.settled.is_some();
            let retry = !attach && !c.session.connected && c.session.connection_error.is_some();
            let cwd = c.session.info.cwd.clone();
            let local = c.remote.is_none();
            if (local && self.project_busy(&cwd)) || (attach && !self.can_open(cx)) {
                cx.notify();
                return;
            }
            #[cfg(feature = "tracy")]
            crate::profile::switch::begin(key, attach);
            if local
                && !self.search.read(cx).value().trim().is_empty()
                && self.hidden_projects.remove(&cwd).is_some()
            {
                self.collapsed.remove(&cwd);
            }
            if restore {
                self.reveal(key);
            }
            if attach {
                self.attach(key, false, w, cx);
            } else if retry {
                self.reconnect(key);
            }
            if !self.is_open_chat(key) {
                self.tab_motion.open(key);
            }
            if self.history.get(self.position) != Some(&key) {
                self.history.truncate(self.position + 1);
                self.history.push(key);
                self.position = self.history.len() - 1;
            }
            self.current = key;
        }
        if w.is_window_active() {
            self.clear_viewed_alert();
        }
        self.layout.open(key, destination);
        if let Some(d) = self.layout.dock(self.layout.focused())
            && let Some(i) = d.tabs.iter().position(|k| *k == key)
        {
            self.tab_scroll.entry(d.id).or_default().scroll_to_item(i);
        }
        self.note_chat_focus(key);
        if self.bot_profile(key).is_some() {
            self.dispatch(Command::Bot(e_runtime::bot::Request::List));
        }
        self.measure_focused_panels(key);
        self.preview_focus = None;
        self.focus_active_surface(w, cx);
        self.menu = None;
        self.menu_terminal_focus = None;
        cx.notify();
    }
    pub fn sync_current(&mut self) {
        if let Some(d) = self.layout.dock(self.layout.focused())
            && d.active != 0
        {
            self.current = d.active;
            self.note_chat_focus(d.active);
        }
    }
    fn note_chat_focus(&mut self, key: Key) {
        if !self.chats.contains_key(&key) {
            return;
        }
        self.voice.focus_chat(key);
        if self.recent_chats.last() != Some(&key) {
            self.recent_chats.retain(|k| *k != key);
            self.recent_chats.push(key);
        }
    }
    fn mark_hidden(&mut self, key: Key) {
        let latest = self
            .chats
            .values()
            .filter_map(|chat| chat.session.hidden_at_ms)
            .max();
        let session = &mut self.chats.get_mut(&key).unwrap().session;
        session.settled = Some(Settlement::Hidden);
        session
            .hidden_at_ms
            .get_or_insert_with(|| hidden_timestamp(latest));
    }
    fn reveal(&mut self, k: Key) {
        let c = self.chats.get_mut(&k).unwrap();
        c.session.settled = None;
        c.session.hidden_at_ms = None;
        self.collapsed.remove(c.session.info.group());
        self.publish_visibility();
    }
    fn editing_queue(&mut self, k: Key) -> bool {
        if let Some(edit) = self
            .chats
            .get_mut(&k)
            .and_then(|chat| chat.composer.queue_edit.as_mut())
        {
            edit.error = Some(
                tr(
                    "请先保存或取消排队消息的修改",
                    "Save or cancel the queued message edit first.",
                )
                .into(),
            );
            return true;
        }
        false
    }
    /// Presentation only. Never feed this back into the composer, controls or unread logic.
    pub(crate) fn row_status(&self, chat: &Chat) -> (Status, Option<u64>) {
        let session = &chat.session;
        let live = self.activity.get(chat.remote.as_ref(), &session.info.id);
        if !self.demo
            && session.connection_error.is_none()
            && (!session.connected || session.synchronized.is_none())
        {
            if let Some(live) = live {
                if live.status() == Status::Idle
                    && matches!(session.status, Status::Unread | Status::Failed)
                {
                    return (session.status, None);
                }
                return (live.status(), live.working_seconds());
            }
            if !session.connected
                && chat.remote.is_none()
                && self.bot_ui.index.last_failed.get(&session.info.id) == Some(&true)
            {
                return (Status::Failed, None);
            }
        }
        let elapsed = session.working_seconds().map(|seconds| {
            live.filter(|v| session.synchronized.as_deref() == Some(v.stream()))
                .and_then(|v| v.working_seconds())
                .unwrap_or(seconds)
        });
        (session.status, elapsed)
    }

    pub(crate) fn row_action(&self, k: Key) -> Option<RowAction> {
        let c = self.chats.get(&k)?;
        if let Some(ws) = &c.remote {
            let page = self.remote.get(ws)?;
            if !self.remote_online(ws) || page.unverified.contains(&k) {
                return None;
            }
            if c.busy()
                || c.session.stopping
                || c.session.recovery == e_runtime::shared_session::RecoveryState::NeedsEnd
            {
                return (c.session.connected && c.session.controller).then_some(RowAction::Stop);
            }
            if c.session.recovery != Default::default() {
                return None;
            }
            return (!c.session.info.id.is_empty()
                && !page.hidden.contains(&k)
                && (c.composer.editor.is_none() || c.session.connected))
                .then_some(RowAction::Hide);
        }
        if self.bot_profile(k).is_some() {
            if c.can_force_end().is_some() && c.blocked_or_recovering() {
                return Some(RowAction::ForceEnd);
            }
            return (c.session.controller && c.session.connected && c.busy())
                .then_some(RowAction::Stop);
        }
        if c.session.settled.is_some() || self.deleting_temporary.contains(&k) {
            return None;
        }
        if c.blocked_or_recovering() && !c.session.info.temporary {
            use e_runtime::shared_session::RecoveryState;
            let running = c.session.status.session_working()
                || !c.session.children.is_empty()
                || c.session.recovery == RecoveryState::NeedsEnd;
            if running && c.can_force_end().is_some() {
                return Some(RowAction::ForceEnd);
            }
            if !c.session.connected || !c.session.controller || (!running && !c.session.stopping) {
                return Some(RowAction::Hide);
            }
            return Some(RowAction::Stop);
        }
        if c.session.recovery != Default::default() {
            use e_runtime::shared_session::RecoveryState;
            return (c.session.connected
                && c.session.controller
                && (!c.session.waiting.is_empty()
                    || !c.session.children.is_empty()
                    || c.session.recovery == RecoveryState::NeedsEnd))
                .then_some(RowAction::Stop);
        }
        Some(if c.busy() || c.session.stopping {
            RowAction::Stop
        } else if c.session.info.temporary {
            if self.voice.active(k) {
                return None;
            }
            RowAction::Delete
        } else {
            RowAction::Hide
        })
    }

    pub(crate) fn shortcut_row_action(&self, k: Key) -> Option<RowAction> {
        let chat = self.chats.get(&k)?;
        if self.bot_profile(k).is_some() || chat.blocks_shortcuts() || chat.blocked_or_recovering()
        {
            return None;
        }
        self.row_action(k)
            .filter(|action| matches!(action, RowAction::Hide | RowAction::Delete))
    }

    pub(crate) fn close_shortcut(&mut self, k: Key, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(action) = self.shortcut_row_action(k) {
            self.run_row_action(k, action, w, cx);
        } else {
            self.request_close(k, w, cx);
        }
    }

    pub(crate) fn run_row_action(
        &mut self,
        k: Key,
        action: RowAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.row_action(k) != Some(action) {
            return;
        }
        let c = &self.chats[&k];
        if action == RowAction::ForceEnd {
            self.request_force_end(k, w, cx);
            return;
        }
        if action == RowAction::Stop {
            if c.session.stopping {
                return;
            }
            if c.composer.editor.is_none() {
                if !self.can_open(cx) {
                    return;
                }
                self.attach(k, false, w, cx);
            } else if !c.session.connected && c.session.connection_error.is_some() {
                self.reconnect(k);
            }
            if self.dispatch(Command::StopAll(k)) {
                self.chats.get_mut(&k).unwrap().session.stopping = true;
            }
            return;
        }
        if self.is_open_chat(k) {
            self.close_chat(k, ChatClose::Dismiss, false, w, cx);
        } else {
            self.dismiss_idle_chat(k, cx);
        }
    }

    fn dismiss_idle_chat(&mut self, k: Key, cx: &App) {
        let Some(action) = self.shortcut_row_action(k) else {
            return;
        };
        let c = &self.chats[&k];
        if c.remote.is_some() {
            self.hide_remote(k);
            return;
        }
        if action == RowAction::Delete {
            if (c.composer.editor.is_some() && (!c.session.connected || !c.session.controller))
                || !c.panels.instances.is_empty()
                || self.actions.busy_under(&c.session.info.cwd)
                || self
                    .panels
                    .values()
                    .any(|panel| panel.cwd().starts_with(&c.session.info.cwd))
            {
                self.local_error(tr(
                    "请先停止任务、关闭相关终端并取得会话控制权，再删除临时会话",
                    "Stop work, close related terminals and take control before deleting this temporary session",
                ));
                return;
            }
            let id = c.session.info.id.clone();
            if self.dispatch(Command::DeleteTemporary(k, id)) {
                self.deleting_temporary.insert(k);
                self.chats.get_mut(&k).unwrap().session.connected = false;
            }
            return;
        }
        if c.blocked_or_recovering() || self.voice.active(k) {
            self.mark_hidden(k);
            self.publish_visibility();
            return;
        }
        let attached = c.composer.editor.is_some();
        if attached && !c.session.connected && c.session.connection_error.is_none() {
            return;
        }
        if !attached || self.dispatch(Command::Detach(k)) {
            self.mark_hidden(k);
            self.publish_visibility();
            let c = &self.chats[&k];
            // A failed first attachment has no ID for a durable draft checkpoint.
            if c.session.info.id.is_empty() && c.composer.has_draft(cx) {
                return;
            }
            if let Some(drafts) = &self.drafts {
                c.composer.checkpoint(drafts, &c.session.info.id, None, cx);
            }
            if attached {
                self.retire(k);
            }
        }
    }

    pub(crate) fn finish_hidden_chat(&mut self, k: Key, cx: &App) {
        if self
            .chats
            .get(&k)
            .is_some_and(|c| c.session.settled == Some(Settlement::Hidden))
            && self.drafts.is_some()
        {
            self.chats.get_mut(&k).unwrap().session.settled = None;
            self.dismiss_idle_chat(k, cx);
        }
    }

    fn confirm_chat_panels(
        &mut self,
        k: Key,
        how: ChatClose,
        confirmed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !confirmed && self.busy_chat_panels(k, cx) {
            self.popup(Menu::ConfirmChatPanels(k, how), w, cx);
            true
        } else {
            false
        }
    }

    pub(crate) fn confirm_close_chat(
        &mut self,
        k: Key,
        how: ChatClose,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match how {
            ChatClose::Close | ChatClose::Dismiss => self.close_chat(k, how, true, w, cx),
            ChatClose::Replace => {
                self.replace_chat(k, true, w, cx);
            }
        }
    }

    pub(crate) fn close_group(&mut self, keys: &[Key], w: &mut Window, cx: &mut Context<Self>) {
        if keys.iter().any(|&k| self.editing_queue(k)) {
            return;
        }
        let busy: Vec<_> = keys
            .iter()
            .copied()
            .filter(|&k| self.busy_chat_panels(k, cx))
            .collect();
        if !busy.is_empty() {
            self.open_context(
                vec![
                    crate::ui::Entry::new(tr("取消", "Cancel"), |_, _, _| {}),
                    crate::ui::Entry::new(
                        tr(
                            "终止内嵌终端任务并关闭这些标签页",
                            "Stop embedded terminal tasks and close these tabs",
                        ),
                        {
                            let keys = keys.to_vec();
                            move |s, w, cx| {
                                if keys.iter().all(|&k| s.is_open_chat(k))
                                    && !keys.iter().any(|&k| s.editing_queue(k))
                                {
                                    if keys
                                        .iter()
                                        .any(|&k| !busy.contains(&k) && s.busy_chat_panels(k, cx))
                                    {
                                        s.close_group(&keys, w, cx);
                                        return;
                                    }
                                    for &k in &keys {
                                        s.close_chat(k, ChatClose::Close, true, w, cx);
                                    }
                                }
                            }
                        },
                    )
                    .danger(),
                ],
                w,
                cx,
            );
            return;
        }
        for &k in keys {
            self.close_chat(k, ChatClose::Close, true, w, cx);
        }
    }

    pub fn request_close(&mut self, k: Key, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.get(&k) {
            if panel.busy(cx) {
                self.popup(Menu::ConfirmTerminal(k), w, cx);
            } else {
                self.close_panel(k, w, cx);
            }
        } else {
            self.close_chat(k, ChatClose::Close, false, w, cx);
        }
    }

    fn close_chat(
        &mut self,
        k: Key,
        how: ChatClose,
        confirmed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leave = !confirmed
            && self.chats.get(&k).is_some_and(|c| {
                (how == ChatClose::Close && (c.blocks_shortcuts() || c.blocked_or_recovering()))
                    || (how == ChatClose::Dismiss
                        && c.remote.is_none()
                        && !c.session.info.temporary
                        && c.blocked_or_recovering())
            });
        if !self.is_open_chat(k)
            || (!leave
                && (self.editing_queue(k) || self.confirm_chat_panels(k, how, confirmed, w, cx)))
        {
            return;
        }
        self.remove_chat_tab(k, leave, w, cx);
        if how == ChatClose::Dismiss {
            self.dismiss_idle_chat(k, cx);
        }
    }

    fn remove_chat_tab(
        &mut self,
        k: Key,
        keep_panels: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self
            .layout
            .dock(self.layout.focused())
            .is_some_and(|d| d.active == k);
        self.remove_tab(k);
        if !keep_panels {
            self.release_chat_panels(k);
        }
        if focused {
            self.focus_active_surface(w, cx);
        }
    }
    fn remove_tab(&mut self, k: Key) {
        self.voice.leave_chat(k);
        if let Some(dock) = self
            .layout
            .docks()
            .into_iter()
            .find(|d| d.tabs.len() > 1 && d.tabs.contains(&k))
            && let Some(index) = dock.tabs.iter().position(|key| *key == k)
            && let Some(bounds) = self
                .tab_scroll
                .get(&dock.id)
                .and_then(|scroll| scroll.bounds_for_item(index))
        {
            self.tab_motion
                .close(dock.id, index, self.title(k), bounds.size.width);
        }
        self.layout.close(k);
        if let Some(c) = self.chats.get_mut(&k) {
            c.motion.flight = None;
            c.motion.callbacks.cancel();
        }
        self.spacing.remove(&k);
        if self.current == k {
            self.current = self
                .layout
                .docks()
                .into_iter()
                .find(|d| d.active != 0 && d.folded.is_none())
                .map_or(0, |d| d.active);
        }
        self.sync_current();
    }
    fn retire(&mut self, k: Key) {
        self.release_chat_panels(k);
        if let Some(c) = self.chats.remove(&k) {
            if !c.session.info.id.is_empty() {
                let next = self.alloc();
                let order = c.session.row_order.unwrap_or(k);
                if let Some(page) = c.remote.as_ref().and_then(|ws| self.remote.get_mut(ws)) {
                    if let Some(slot) = page.keys.iter_mut().find(|slot| **slot == k) {
                        *slot = next;
                    }
                    if page.hidden.remove(&k) {
                        page.hidden.insert(next);
                    }
                    if page.unverified.remove(&k) {
                        page.unverified.insert(next);
                    }
                    page.refresh_attached.remove(&k);
                }
                let mut retired = c.retired();
                retired.session.row_order = Some(order);
                self.chats.insert(next, retired);
                for key in &mut self.history {
                    if *key == k {
                        *key = next;
                    }
                }
            } else {
                self.history.retain(|v| *v != k);
                self.position = self.position.min(self.history.len().saturating_sub(1));
            }
        }
    }
    pub fn send(
        &mut self,
        k: Key,
        delivery: PromptDelivery,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_draft(k, delivery, false, w, cx);
    }

    pub(crate) fn submit_draft(
        &mut self,
        k: Key,
        delivery: PromptDelivery,
        literal: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.voice.active(k) || self.deleting_temporary.contains(&k) {
            return;
        }
        let Some(c) = self.chats.get(&k) else { return };
        if let Some(reason) = c.send_blocker() {
            if c.composer.outbox.full() {
                self.input_error(k, reason);
            }
            return;
        }
        let Some(editor) = c.input_editor().cloned() else {
            return;
        };
        let content = editor.read(cx).content();
        let raw = content.text();
        let Some(body) = crate::ui::citations::submitted(&content, &c.session.info.id) else {
            self.input_error(
                k,
                tr("引用内容过长", "Reply references exceed the size limit"),
            );
            return;
        };
        if body.trim().is_empty() && c.composer.attachments.files.is_empty() {
            return;
        }
        let line = raw.trim_start();
        let name = line.split_whitespace().next().unwrap_or_default();
        let slash = !literal
            && name
                .strip_prefix('/')
                .is_some_and(|tail| !tail.is_empty() && !tail.contains('/'));
        if slash && (c.session.opening_new || c.composer.pending().is_some()) {
            self.input_error(
                k,
                tr(
                    "请等待当前请求完成",
                    "Wait for the current request to finish.",
                ),
            );
            return;
        }
        if slash && !self.known_command(k, line, name) {
            self.popup(Menu::ConfirmText(k, delivery), w, cx);
            return;
        }
        if slash && body != raw.as_str() {
            self.input_error(
                k,
                tr(
                    "命令不能包含回复引用",
                    "Commands cannot contain reply references",
                ),
            );
            return;
        }
        if slash && !c.composer.attachments.files.is_empty() {
            self.input_error(
                k,
                tr(
                    "请移除附件后再执行命令",
                    "Remove attachments before running a command.",
                ),
            );
            return;
        }
        let draft = &c.composer.attachments;
        let message = if c.remote.is_some() {
            draft.files.values().all(Option::is_some).then_some(body)
        } else {
            draft.message(&body)
        };
        let Some(text) = message else {
            self.input_error(
                k,
                tr(
                    "请等待附件处理完成",
                    "Wait for attachments to finish importing.",
                ),
            );
            return;
        };
        if slash && self.local_command(k, &text, w, cx) {
            return;
        }
        let c = &self.chats[&k];
        let btw = slash && name == "/btw";
        if let Some(reason) = c.send_blocker() {
            self.input_error(k, reason);
            return;
        }
        if let Some(ws) = &c.remote
            && self
                .remote
                .get(ws)
                .and_then(remote::RemoteProject::route)
                .is_none()
        {
            self.input_error(k, tr("主机没有可用的 Agent", "No agents available on host"));
            return;
        }
        if !slash {
            if text.len() > e_agent_store::offline::MAX_TEXT_BYTES {
                self.input_error(
                    k,
                    tr(
                        "消息超过服务允许的长度，未发送",
                        "Message exceeds server length limit. Not sent.",
                    ),
                );
                return;
            }
            self.capture_message(k, text, delivery, w, cx);
            return;
        }
        let command = if btw {
            if text.split_whitespace().nth(1).is_none() {
                self.input_error(k, tr("用法：/btw <问题>", "Usage: /btw <question>"));
                return;
            }
            Command::Btw(k, text.clone())
        } else {
            let Some(directory) = c.session.directory.clone() else {
                self.input_error(
                    k,
                    tr(
                        "请先激活会话；扩展命令和技能仅限 Pi",
                        "Activate a conversation first. Extensions and skills require Pi.",
                    ),
                );
                return;
            };
            Command::Native(k, text.clone(), directory, delivery)
        };
        if self.dispatch(command) {
            let c = self.chats.get_mut(&k).unwrap();
            c.set_feedback(None);
            c.composer
                .input_history
                .record(editor.read(cx), &c.composer.attachments);
            c.composer.cleared_send = false;
            c.composer.edited();
            c.composer.pending_command = Some(text);
        }
    }
    fn receive(&mut self, e: Event, w: &mut Window, cx: &mut Context<Self>) {
        zone!("Desktop.Receive");
        #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
        crate::acceptance::desktop_event(&e);
        use Event::*;
        let completion_update = match &e {
            Models(_) => Some((self.current, true)),
            Attached(k, _) | Directory(k, _) | Disconnected(k, _) => Some((*k, false)),
            _ => None,
        };
        match e {
            ConfirmWithdrawal(k, review) => {
                if self.current == k {
                    if review.count == 1 {
                        self.dispatch(Command::WithdrawAll(k, review));
                    } else {
                        self.popup(Menu::ConfirmWithdrawal(k, review), w, cx);
                    }
                }
            }
            SetupScan(token, installed, configured) => {
                self.setup_scan(token, Some(installed), configured)
            }
            SetupScanFailed(token) => self.setup_scan(token, None, None),
            SetupSaved(result) => self.setup_saved(result, w, cx),
            ProjectMemoryChanged => self.invalidate_project_memory(),
            ProjectMemory(token, result) => self.receive_project_memory(token, result, w, cx),
            ProjectMemoryPreference(token, result) => self.receive_memory_preference(token, result),
            Activity(view) => {
                let next = view.borrow().clone();
                self.receive_activity(next, w);
            }
            Synchronized(k, stream) => {
                if let Some(chat) = self.chats.get_mut(&k) {
                    chat.session.synchronized = Some(stream);
                }
            }
            Devices(state) => {
                self.update_devices(*state, cx);
                self.sync_visitor_review(w, cx);
                let online = self
                    .devices
                    .data
                    .projects
                    .iter()
                    .filter(|p| self.online(p))
                    .map(|p| p.key.clone())
                    .collect::<HashSet<_>>();
                self.branches.retain_remote(&online);
                self.reconcile_remote(w, cx);
                self.search_remote(cx);
            }
            RemoteList {
                workspace,
                request,
                result,
            } => {
                self.remote_list(workspace, request, result, w, cx);
                self.search_remote(cx);
            }
            Control(k, controller) => {
                if let Some(c) = self.attachment_owner(k) {
                    c.session.opening_new = false;
                    if !controller {
                        c.composer.outbox.leave_controller();
                        c.refresh_footer();
                    }
                }
                self.update_control(k, controller, w, cx);
                if controller {
                    self.drain_outbox(k, w, cx);
                } else {
                    self.cancel_force_end_confirmation(k, w, cx);
                }
            }
            AssignmentInput(k, signal) => {
                if let Some(chat) = self.chats.get_mut(&k)
                    && chat.remote.is_none()
                    && chat.session.controller
                    && chat.session.connected
                {
                    chat.session.assignment_input = Some((signal, None));
                }
            }
            TakeoverFailed(k, reason) => {
                if let Some(c) = self.chats.get_mut(&k)
                    && matches!(c.session.takeover, Takeover::Pending)
                {
                    c.session.takeover = Takeover::Failed(reason);
                }
            }
            DeliveryUnknown(k, text, warning) => {
                if let Some(c) = self.attachment_owner(k)
                    && c.composer.rejected(&text)
                {
                    c.fail_outbox(None, w, cx);
                    c.composer.delivery_warning = Some(warning);
                    c.motion.flight = None;
                    c.motion.read_time = None;
                }
            }
            DecisionUnknown(k, warning) => {
                if let Some(c) = self.attachment_owner(k) {
                    c.session.decision_warning = Some(warning);
                }
            }
            DecisionFailed(k, error) => {
                if let Some(c) = self.chats.get_mut(&k) {
                    c.session.decision_error = Some(error);
                }
            }
            QuestionsFailed(k, nonce, error) => {
                if let Some(panel) = self
                    .chats
                    .get_mut(&k)
                    .and_then(|chat| chat.questions.as_mut())
                {
                    panel.failed(nonce, error);
                }
            }
            RemoteMedia(k, media) => {
                if let Some(chat) = self.chats.get_mut(&k).filter(|c| c.remote.is_some()) {
                    chat.media = Some(media);
                }
            }
            PairingIssued {
                request,
                generation,
                code,
            } => self.pairing_issued(request, generation, code),
            PairingIssueFailed(request) => self.pairing_issue_failed(request, cx),
            PairingUnavailable(request) => self.pairing_unavailable(request),
            BotIndex(index) => self.bot_ui.index = std::rc::Rc::new(index),
            Bots(request, result) => self.receive_bots(request, result, w, cx),
            Sessions(rows) => {
                let first = !self.loaded;
                self.list(rows, w, cx);
                self.publish_visibility();
                self.sync_lan_projects(first);
            }
            Title(k, title) => {
                let old = self.title(k);
                if let Some(chat) = self.chats.get_mut(&k) {
                    if chat.remote.is_none() {
                        self.aliases.remove(&chat.session.info.id);
                    }
                    if old != title && !self.reduced && !self.system_reduced {
                        chat.motion.old_title = Some((old.into(), Instant::now()));
                    }
                    chat.session.info.title = title;
                }
            }
            DictationFixture(fixture) if self.demo => self.voice.set_fixture(fixture),
            DictationFixture(_) => {}
            ManageDevicesFixture => {
                if self.demo && cfg!(any(debug_assertions, feature = "device-entry")) {
                    self.open_devices(w, cx);
                }
            }
            PermissionLevel(value) => {
                self.permission_level = value;
                if let Some(global) = value {
                    for chat in self.chats.values_mut() {
                        if let Some(permissions) = &mut chat.session.permissions {
                            permissions.global = global;
                        }
                    }
                }
            }
            SessionPermissions(k, value) => {
                if let Some(chat) = self.chats.get_mut(&k).filter(|c| c.remote.is_none()) {
                    chat.session.permissions = Some(value);
                    self.permission_level = Some(value.global);
                }
            }
            Prompts(result) => self.prompts.load(result, w, cx),
            PasteLimit(limit) => {
                self.paste_file_bytes = limit;
                if !self.paste_limit_dirty && self.paste_limit_error.is_none() {
                    self.paste_limit
                        .update(cx, |e, cx| e.set_value(limit.to_string(), w, cx));
                }
            }
            TemporaryCreated(info, dock) => {
                let key = self.alloc();
                self.insert(key, info, Preview::default());
                self.activate(key, dock, w, cx);
            }
            TemporaryDeleted(key, result) => {
                if !self.deleting_temporary.remove(&key) {
                    return;
                }
                if let Err(message) = result {
                    self.report(crate::notifications::Notification::new(
                        Source::Local,
                        Kind::Transient,
                        Level::Error,
                        Some(key),
                        message,
                    ));
                    if self.chats[&key].composer.editor.is_some() {
                        self.connect(key, false);
                    }
                } else {
                    let chat = self.chats.remove(&key).unwrap();
                    self.reminders.remove_local(&chat.session.info.id);
                    self.aliases.remove(&chat.session.info.id);
                    self.statuses.remove(&chat.session.info.id);
                    self.history.retain(|k| *k != key);
                    self.position = self.position.min(self.history.len().saturating_sub(1));
                }
            }
            ProjectDeleted(path, result) => self.project_deleted(path, result),
            SessionDeleted(key, result) => self.session_deleted(key, result),
            Discovery(id, status) => {
                self.discovery.insert(id, status);
            }
            Usage(id, windows) => self.usage.update(id, windows),
            Models(m) => {
                for id in e_runtime::local_catalog::USAGE_AGENTS {
                    if !m.iter().any(|r| r.backend == id) {
                        self.usage.remove(id);
                    }
                }
                self.discovery
                    .retain(|id, _| m.iter().any(|r| r.backend == *id));
                for chat in self.chats.values_mut() {
                    if chat.remote.is_none()
                        && chat.composer.selection.as_ref().is_some_and(|sel| {
                            sel.backend != chat.session.info.route.backend
                                && !m.iter().any(|r| r.backend == sel.backend)
                        })
                    {
                        chat.composer.selection = None;
                    }
                }
                self.models = m;
                if matches!(self.menu, Some((Menu::Models(_), _))) {
                    self.picker.refresh(&self.models);
                }
            }
            Preferences(startup, marks) => {
                self.startup = startup;
                self.marks = marks;
            }
            Efforts(data) => self.efforts = data,
            Notification(notice) => self.report(notice),
            Attached(k, mut info) => {
                let bot = self.bot_profile(k).is_some();
                if let Some(c) = self.chats.get_mut(&k) {
                    if c.remote.is_some() {
                        if !info.cwd.as_os_str().is_empty()
                            || info.id.len() != 32
                            || !info.id.bytes().all(|b| b.is_ascii_hexdigit())
                            || (!c.session.info.id.is_empty() && c.session.info.id != info.id)
                        {
                            return;
                        }
                        if let Some(page) = c.remote.as_ref().and_then(|ws| self.remote.get_mut(ws))
                        {
                            page.unverified.remove(&k);
                        }
                    }
                    if info.title.trim().is_empty()
                        || info.title == e_agent_store::offline::DEFAULT_CONVERSATION_TITLE
                    {
                        info.title.clone_from(&c.session.info.title);
                    }
                    if !c.session.connected && !c.session.opening_new {
                        c.motion.flight = None;
                    }
                    info.temporary = c.session.info.temporary;
                    info.bot_created_ms = c.session.info.bot_created_ms;
                    if c.session.info.cwd != info.cwd {
                        c.transcript.markdown.take();
                    }
                    c.session.info = info;
                    if !c.session.info.id.is_empty()
                        && std::mem::take(&mut c.reminder_before_attach)
                    {
                        c.set_reminder(&mut self.reminders, true);
                    }
                    c.session.connection_error = None;
                    c.session.connected = true;
                    if !bot
                        && c.remote.is_none()
                        && !c.session.info.temporary
                        && !self.projects.contains(&c.session.info.cwd)
                    {
                        self.projects.push(c.session.info.cwd.clone());
                    }
                }
            }
            BotReply(key, sequence) => {
                if let Some(id) = self.bot_profile(key).map(|profile| profile.id.clone()) {
                    self.bot_unread.entry(id).or_default().receive(sequence);
                }
            }
            other => {
                let k = match &other {
                    Directory(k, _)
                    | ContextUsage(k, _)
                    | Responding(k, _)
                    | ModelProgress(k, _)
                    | InputMode(k, _)
                    | State(k, _)
                    | Recovery(k, ..)
                    | Transcript(k, ..)
                    | Callback(k, ..)
                    | Children(k, _)
                    | CallbacksPaused(k, _)
                    | WorktreeCount(k, _)
                    | Decision(k, _)
                    | Questions(k, _)
                    | Route(k, _)
                    | Disconnected(k, _)
                    | Queue(k, _)
                    | Edited(k, _)
                    | Accepted(k, _)
                    | TrustCanceled(k, _)
                    | Rejected(k, ..) => *k,
                    _ => unreachable!(),
                };
                let bot_transcript =
                    matches!(other, Transcript(..) | Callback(..)) && self.bot_profile(k).is_some();
                let Some(c) = self.chats.get_mut(&k) else {
                    if let Some(held) = self.remote.values_mut().find_map(|p| p.held_chat(k)) {
                        match other {
                            Accepted(_, _) => {
                                held.submission_accepted(None, &mut self.reminders, w, cx)
                            }
                            Rejected(_, text, err, source) => {
                                if held.composer.rejected(&text) {
                                    if held.composer.outbox.sending().is_some() {
                                        held.fail_outbox(Some(&err), w, cx);
                                    } else {
                                        self.report(crate::notifications::Notification::new(
                                            source,
                                            Kind::Input,
                                            Level::Error,
                                            Some(k),
                                            err,
                                        ));
                                    }
                                }
                            }
                            Disconnected(_, error) => {
                                held.disconnect_input(w, cx);
                                held.session.disconnected(error);
                            }
                            _ => (),
                        }
                    }
                    return;
                };
                let other = if let Callback(_, rows, batch, tasks) = other {
                    if !batch.reset()
                        && c.viewport.at_end()
                        && !c.viewport.manual_scroll
                        && !cx.reduce_motion()
                        && self.drag.is_none()
                        && self
                            .layout
                            .docks()
                            .iter()
                            .any(|dock| dock.active == k && dock.folded.is_none())
                    {
                        c.motion.callbacks.begin(tasks);
                    }
                    c.session.children = rows;
                    Transcript(k, batch)
                } else {
                    other
                };
                let drain = matches!(
                    other,
                    Accepted(..) | Decision(_, None) | Questions(_, None) | State(_, Status::Idle)
                );
                let watching = c.session.settled == Some(Settlement::Watching);
                let blocked = matches!(
                    other,
                    State(_, Status::Blocked | Status::Failed) | Rejected(..) | Disconnected(..)
                );
                let finished = matches!(other, State(_, Status::Idle | Status::Unread))
                    && !c.composer.submitting();
                let mut feedback = None;
                match other {
                    Children(_, rows) => c.session.children = rows,
                    CallbacksPaused(_, paused) => c.session.callbacks_paused = paused,
                    WorktreeCount(_, count) => c.session.info.worktree_count = count,
                    Directory(_, directory) => {
                        c.session.directory = directory.filter(|_| c.remote.is_none())
                    }
                    ContextUsage(_, usage) => c.session.context = usage,
                    Responding(_, responding) => c.session.responding = responding,
                    ModelProgress(_, progress) => c.session.model_progress = progress,
                    InputMode(_, mode) => c.session.input_mode = mode,
                    Route(_, route) => {
                        if c.composer.selection.as_ref() == Some(&route) {
                            c.composer.selection = None;
                        }
                        c.session.info.route = route;
                    }
                    Recovery(_, state, fence) => {
                        if state != e_runtime::shared_session::RecoveryState::Ready
                            && state != c.session.recovery
                        {
                            c.hold_buffered(w, cx);
                        }
                        c.session.recovery = state;
                        c.session.force_end = fence;
                    }
                    State(_, s) => {
                        if self.edit_overview && !matches!(s, Status::Working | Status::Blocked) {
                            c.finish_edit_overview(k, cx);
                        }
                        if s == Status::Failed {
                            c.motion.read_time = None;
                        }
                        c.session.set_status(s);
                    }
                    Transcript(_, batch) => {
                        zone!("Session.ApplyTranscript");
                        let (origin, reset) = (batch.origin, batch.reset());
                        let timing = c.transcript.timing_tools;
                        let anchor = c.anchor();
                        let initial = c.transcript.index.view == 0;
                        let (first, inserted) = match c.transcript.apply(batch) {
                            Applied::Ignore => return,
                            Applied::Resync(view) => {
                                c.motion.callbacks.cancel();
                                let commands = self.commands.clone();
                                cx.spawn(async move |_, _| {
                                    let _ = commands.send(Command::Resync(k, view)).await;
                                })
                                .detach();
                                return;
                            }
                            // The first visible suffix of a blank answer needs a new row.
                            Applied::Suffix(index)
                                if bot_transcript
                                    && matches!(&c.transcript.items[index], Item::Answer(a) if !a.text.trim_start().is_empty())
                                    && chat::Transcript::row_for_item(
                                        &c.transcript.rows,
                                        index,
                                    )
                                    .is_none() =>
                            {
                                (index, Vec::new())
                            }
                            Applied::Suffix(index) => {
                                if let Some(list) = &c.viewport.list
                                    && let Some(row) =
                                        chat::Transcript::row_for_item(&c.transcript.rows, index)
                                {
                                    list.remeasure_items(row..row + 1);
                                    c.gallery.heights.remove(&row);
                                    c.gallery.dirty = true;
                                }
                                return;
                            }
                            Applied::Changed {
                                first, inserted, ..
                            } => (first, inserted),
                        };
                        if self.edit_overview {
                            if reset {
                                c.clear_edit_overviews();
                            }
                            if origin == TranscriptOrigin::Live {
                                c.track_edit_rows(&inserted);
                            }
                        }
                        if reset {
                            c.viewport.deferred_wheel = px(0.);
                            #[cfg(feature = "tracy")]
                            crate::profile::switch::snapshot(k);
                        }
                        c.composer.outbox.projected(|id| {
                            inserted
                                .iter()
                                .cloned()
                                .flatten()
                                .any(|i| c.transcript.submission(i) == Some(id))
                        });
                        if bot_transcript {
                            c.update_read_time(k, origin, reset, &inserted, cx);
                        }
                        // A single UI update can drain both a snapshot and live changes.
                        c.motion.received(origin, reset || !inserted.is_empty());
                        c.session.observe_title(&c.transcript.items);
                        if c.transcript.timing_tools && !timing {
                            self.elapsed_tick = None;
                        }
                        c.preview
                            .reconcile(&c.transcript, initial, origin, &inserted);
                        if c.remote.is_some() {
                            c.update_rows(
                                first,
                                anchor,
                                origin == TranscriptOrigin::History,
                                w.viewport_size().height,
                                self.compact_tool_calls,
                                false,
                            );
                            return;
                        }
                        if reset || first == 0 {
                            let visible: HashSet<_> = c
                                .transcript
                                .items
                                .iter()
                                .filter_map(|item| match item {
                                    Item::User(text) => {
                                        attachments::split(text).map(|(_, mapping)| mapping)
                                    }
                                    _ => None,
                                })
                                .collect();
                            c.transcript.sent_files.retain(|mapping, cards| {
                                visible.contains(mapping.as_str()) && (!reset || !cards.is_empty())
                            });
                        }
                        for i in inserted.into_iter().flatten() {
                            let Item::User(text) = &c.transcript.items[i] else {
                                continue;
                            };
                            let source = c.transcript.index.source(i);
                            let Some((_, mapping)) = attachments::split(text) else {
                                continue;
                            };
                            if c.transcript.sent_files.contains_key(mapping) {
                                continue;
                            }
                            let Some(lines) = attachments::receipt(mapping, &self.receipts) else {
                                continue;
                            };
                            let lines = lines.to_vec();
                            let mapping = mapping.to_owned();
                            c.transcript.sent_files.insert(mapping.clone(), vec![]);
                            cx.spawn(async move |view, cx| {
                                let (mapping, cards) = cx
                                    .background_spawn(async move {
                                        let cards = attachments::restore(&mapping, &lines)
                                            .unwrap_or_default();
                                        (mapping, cards)
                                    })
                                    .await;
                                let _ = view.update(cx, |s, cx| {
                                    if let Some(c) = s.chats.get_mut(&k)
                                        && c.transcript.index.current(source).is_some()
                                    {
                                        c.transcript.sent_files.insert(mapping, cards);
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                        }
                        let evicted = c.gallery.sync(
                            k,
                            &c.transcript.items,
                            &c.transcript.index,
                            &c.session.info.cwd,
                            w,
                            cx,
                        );
                        c.update_rows(
                            first,
                            anchor,
                            origin == TranscriptOrigin::History,
                            w.viewport_size().height,
                            self.compact_tool_calls,
                            bot_transcript,
                        );
                        c.invalidate_images(&evicted);
                    }
                    Decision(_, d) => {
                        if c.remote.is_some()
                            && matches!(
                                d,
                                Some((_, crate::port::DecisionReview::WorkspaceTrust { .. }))
                            )
                        {
                            return;
                        }
                        if d.as_ref().map(|(id, _)| id)
                            != c.session.decision.as_ref().map(|(id, _)| id)
                        {
                            c.session.decision_error = None;
                        }
                        c.session.review_scroll = ScrollHandle::new();
                        c.session.decision = d;
                    }
                    Questions(_, prompt) => {
                        if let Some(prompt) = prompt.filter(|p| !p.questions.is_empty()) {
                            if let Some(panel) =
                                c.questions.as_mut().filter(|p| p.nonce() == prompt.nonce)
                            {
                                panel.refresh(prompt);
                            } else {
                                c.questions = Some(crate::ui::QuestionPanel::new(prompt, w, cx));
                            }
                        } else {
                            c.questions = None;
                        }
                        if let Some(list) = &c.viewport.list {
                            let footer = c.transcript.rows.len();
                            list.remeasure_items(footer..footer + 1);
                        }
                    }
                    Queue(_, rows) => {
                        c.composer.outbox.projected_waiting(|id| {
                            rows.iter().any(|q| {
                                q.entry.id == id && c.transcript.in_waiting_strip(&q.entry)
                            })
                        });
                        c.session.waiting = rows;
                        c.refresh_footer();
                    }
                    Edited(_, result) => {
                        if let Some(edit) = &mut c.composer.queue_edit {
                            edit.saving = false;
                            match result {
                                Err(error) => edit.error = Some(error),
                                Ok(saved)
                                    if crate::ui::citations::submitted_queued(
                                        &edit.editor.read(cx).content(),
                                        &c.session.info.id,
                                        &edit.target.entry.text,
                                    )
                                    .as_deref()
                                        == Some(&saved) =>
                                {
                                    c.composer.queue_edit = None;
                                }
                                Ok(saved) => {
                                    if let Some(row) = c.session.waiting.iter().find(|row| {
                                        row.entry.id == edit.target.entry.id
                                            && row.entry.text == saved
                                            && row.entry.editable()
                                    }) {
                                        edit.target = row.clone();
                                    }
                                }
                            }
                        }
                    }
                    Accepted(_, submission) => {
                        c.submission_accepted(submission, &mut self.reminders, w, cx);
                        if c.remote.is_none()
                            && let Some(drafts) = &self.drafts
                        {
                            c.composer.checkpoint(drafts, &c.session.info.id, None, cx);
                        }
                    }
                    TrustCanceled(_, text) => {
                        if c.remote.is_none() && std::mem::take(&mut c.composer.cleared_send) {
                            c.restore_unsent(&text, w, cx);
                        }
                    }
                    Rejected(_, text, err, source) => {
                        if !c.composer.rejected(&text) {
                            return;
                        }
                        if c.composer.outbox.sending().is_some() {
                            c.fail_outbox(Some(&err), w, cx);
                        } else {
                            feedback = Some(crate::notifications::Notification::new(
                                source,
                                Kind::Input,
                                Level::Error,
                                Some(k),
                                err,
                            ));
                        }
                        c.motion.flight = None;
                        c.motion.read_time = None;
                    }
                    Disconnected(_, err) => {
                        if self.edit_overview {
                            c.transcript.edits.pending.clear();
                        }
                        c.motion.callbacks.cancel();
                        c.media = None;
                        c.motion.read_time = None;
                        c.session.disconnected(err);
                        c.transcript.disconnected();
                        if let Some(edit) = &mut c.composer.queue_edit {
                            edit.saving = false;
                        }
                        c.motion.flight = None;
                        c.disconnect_input(w, cx);
                    }
                    _ => unreachable!(),
                }
                if c.session.stopping && (blocked || !c.busy()) {
                    c.session.stopping = false;
                }
                if let Some(feedback) = feedback {
                    self.report(feedback);
                }
                if drain {
                    self.drain_outbox(k, w, cx);
                }
                if watching && (blocked || finished) {
                    if blocked {
                        let c = self.chats.get_mut(&k).unwrap();
                        if c.session.status != Status::Failed {
                            c.session.set_status(Status::Blocked);
                        }
                    }
                    if self.dispatch(Command::Detach(k)) {
                        if blocked {
                            self.reveal(k);
                        } else {
                            self.mark_hidden(k);
                        }
                        self.retire(k);
                    } else {
                        self.reveal(k);
                        self.retire(k);
                    }
                }
            }
        }
        if let Some((key, models_only)) = completion_update {
            self.refresh_completion_catalog(key, models_only, w, cx);
        }
    }
}
