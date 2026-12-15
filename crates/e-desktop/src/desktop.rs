use crate::port::transcript::{Anchor, Applied, Index};
use crate::{
    layout::{Id, Layout, Rect},
    motion::Transition,
    port::{Command, Commands, Event, Events, Item, Key, Session, Status, TranscriptOrigin},
    settings::{Preview, Saved, Settlement},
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

mod projects;
use crate::attachments;
use crate::i18n::{Language, tr};

pub struct QueueEdit {
    pub target: std::sync::Arc<crate::port::Queued>,
    pub editor: Entity<TextareaState>,
    pub saving: bool,
    pub error: Option<String>,
}

pub struct Chat {
    pub info: Session,
    pub old_title: Option<(String, Instant)>,
    pub voice_preview: Option<String>,
    pub status: Status,
    pub settled: Option<Settlement>,
    work_since: Instant,
    work_elapsed: Duration,
    pub selection: Option<Route>,
    pub context: Option<String>,
    pub pending: Option<String>,
    pub waiting: Vec<std::sync::Arc<crate::port::Queued>>,
    pub queue_edit: Option<QueueEdit>,
    pub attachments: attachments::Draft,
    pub input_history: crate::ui::InputHistory,
    pub sent_files: attachments::History,
    pub directory: Option<std::sync::Arc<crate::port::Directory>>,
    pub last_answer: Option<usize>,
    pub responding: bool,
    pub timing_tools: bool,
    pub flight: Option<crate::content::SendFlight>,
    pub manual_scroll: bool,
    pub return_to_bottom: Option<Transition<f32>>,
    pub show_empty: bool,
    pub editor: Option<Entity<TextareaState>>,
    pub composer_hint: SharedString,
    pub connected: bool,
    pub controller: bool,
    pub error: Option<String>,
    pub decision: Option<(u64, String)>,
    pub children: Vec<crate::port::ChildRow>,
    pub items: Vec<Item>,
    pub index: Index,
    markdown: OnceCell<crate::content::MarkdownWorkspace>,
    pub rows: Vec<crate::content::Row>,
    pub gallery: crate::ui::Gallery,
    expanded: HashSet<usize>,
    pub fold_motion: Option<(std::ops::Range<usize>, Instant)>,
    pub list: Option<ListState>,
    pub selected: Option<usize>,
    pub manual_preview: bool,
    pub previous_token: usize,
    pub older: bool,
    pub scrolling_up: bool,
    pub scroll: ScrollHandle,
    pub detail: ScrollHandle,
    pub prefs: Preview,
    pub auto_hidden: bool,
    pub last_width: f32,
    pub full: bool,
    pub width: Option<Transition<f32>>,
    pub history_pending: bool,
    pub transcript_scope: base::TextSelectionScopeId,
    pub preview_scope: base::TextSelectionScopeId,
}
impl Chat {
    fn new(info: Session, status: Status, prefs: Preview) -> Self {
        Self {
            info,
            status,
            settled: None,
            old_title: None,
            voice_preview: None,
            work_since: Instant::now(),
            work_elapsed: Duration::ZERO,
            selection: None,
            context: None,
            pending: None,
            waiting: vec![],
            queue_edit: None,
            attachments: Default::default(),
            input_history: Default::default(),
            sent_files: Default::default(),
            directory: None,
            last_answer: None,
            responding: false,
            timing_tools: false,
            flight: None,
            manual_scroll: false,
            return_to_bottom: None,
            show_empty: false,
            editor: None,
            composer_hint: SharedString::default(),
            connected: false,
            controller: false,
            error: None,
            decision: None,
            children: Vec::new(),
            items: vec![],
            index: Index::default(),
            markdown: OnceCell::new(),
            rows: vec![],
            gallery: Default::default(),
            expanded: HashSet::new(),
            fold_motion: None,
            list: None,
            selected: None,
            manual_preview: false,
            previous_token: 0,
            older: false,
            scrolling_up: false,
            scroll: ScrollHandle::new(),
            detail: ScrollHandle::new(),
            prefs,
            auto_hidden: true,
            last_width: 0.,
            full: false,
            width: None,
            history_pending: true,
            transcript_scope: base::TextSelectionScopeId::new(),
            preview_scope: base::TextSelectionScopeId::new(),
        }
    }
    fn set_status(&mut self, status: Status) {
        if self.status == status {
            return;
        }
        if self.status.session_working() {
            self.work_elapsed += self.work_since.elapsed();
        }
        match status {
            Status::Working | Status::ChildrenOnly => self.work_since = Instant::now(),
            Status::Idle | Status::Unread => self.work_elapsed = Duration::ZERO,
            Status::Blocked => {}
        }
        self.status = status;
    }
    pub fn working_seconds(&self) -> Option<u64> {
        self.status
            .session_working()
            .then(|| (self.work_elapsed + self.work_since.elapsed()).as_secs())
    }
    pub(crate) fn markdown(&self) -> &crate::content::MarkdownWorkspace {
        self.markdown
            .get_or_init(|| crate::content::MarkdownWorkspace::new(&self.info.cwd))
    }
    pub fn route(&self) -> &Route {
        self.selection.as_ref().unwrap_or(&self.info.route)
    }
    fn grouped_rows(&self) -> Vec<crate::content::Row> {
        let expanded = self
            .expanded
            .iter()
            .filter_map(|&t| self.index.resolve(t))
            .collect();
        crate::content::rows(&self.items, &expanded)
    }

    pub fn toggle_fold(&mut self, token: usize) {
        let Some(key) = self.index.resolve(token) else {
            return;
        };
        let Some(index) = self
            .rows
            .iter()
            .position(|r| r.items.start == key && r.fold.is_some())
        else {
            return;
        };
        self.fold_motion = Some((self.rows[index].items.clone(), Instant::now()));
        if !self.expanded.remove(&token) {
            self.expanded.insert(token);
        }
        let rows = self.grouped_rows();
        if let Some(list) = &self.list {
            let old = self.rows.len();
            // A bottom-aligned list uses the end sentinel rather than its first visible row.
            if rows.len() > old && list.logical_scroll_top().item_ix > index {
                list.scroll_by(-list.viewport_bounds().size.height);
            }
            list.splice(
                index + 1..index + 1 + old.saturating_sub(rows.len()),
                rows.len().saturating_sub(old),
            );
            list.remeasure_items(index..index + 1);
        }
        self.rows = rows;
        self.gallery.heights.clear();
        self.gallery.dirty = true;
        self.return_to_bottom = None;
        self.manual_scroll = true;
    }
    fn anchor(&self) -> Option<(Anchor, Pixels)> {
        let list = self.list.as_ref()?;
        if list.is_following_tail() {
            return None;
        }
        let top = list.logical_scroll_top();
        let row = self.rows.get(top.item_ix)?;
        Some((self.index.anchor(row.items.start), top.offset_in_item))
    }

    fn update_rows(
        &mut self,
        first: usize,
        anchor: Option<(Anchor, Pixels)>,
        history: bool,
        viewport_height: Pixels,
    ) {
        if history {
            self.fold_motion = None;
        }
        let items = &self.items;
        let rows = self.grouped_rows();
        self.expanded = rows
            .iter()
            .filter(|row| row.fold.is_some() && row.items.is_empty())
            .map(|row| self.index.token(row.items.start))
            .collect();
        let old = self.rows.len();
        let count = rows.len();
        if count == 0
            || (!self.older && items.len() <= 32 && self.list.is_none() && !self.gallery.active())
        {
            self.list = None;
        } else if let Some(list) = &self.list {
            if count != old {
                list.splice(count.min(old)..old, count.saturating_sub(old));
            }
            let unchanged = rows
                .iter()
                .zip(&self.rows)
                .take_while(|(a, b)| a == b && a.items.end <= first)
                .count();
            // The next item determines spacing and whether an answer has a copy row.
            list.remeasure_items(unchanged.saturating_sub(1)..count + 1);
            if let Some((anchor, offset_in_item)) = anchor
                && let Some(index) = anchor.restore(&self.index)
                && let Some(item_ix) = rows.iter().position(|row| row.items.contains(&index))
            {
                list.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item,
                });
            }
        } else {
            // Pixel paging needs one measured page above the viewport. Unmeasured rows
            // have zero height, so a larger upward seek could skip the entire history.
            let list = ListState::new(count + 1, ListAlignment::Bottom, viewport_height);
            list.set_follow_mode(FollowMode::Tail);
            if old != 0 && !self.at_end() {
                list.scroll_to(ListOffset {
                    item_ix: if history {
                        count.saturating_sub(old)
                    } else {
                        0
                    },
                    offset_in_item: (-self.scroll.offset().y).max(px(0.)),
                });
            }
            self.list = Some(list);
        }
        self.rows = rows;
    }
    pub fn at_end(&self) -> bool {
        if let Some(list) = &self.list {
            return list.is_following_tail();
        }
        self.bottom_gap() <= 6.
    }
    pub fn bottom_gap(&self) -> f32 {
        let gap = if let Some(list) = &self.list {
            if list.is_following_tail() {
                return 0.;
            }
            list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y
        } else {
            self.scroll.max_offset().y + self.scroll.offset().y.min(px(0.))
        };
        f32::from(gap).max(0.)
    }
    pub fn selected_index(&self) -> Option<usize> {
        self.selected.and_then(|t| self.index.resolve(t))
    }

    fn restore_selection(&mut self) {
        let legacy = self.prefs.selected.take();
        let restored = match self.prefs.selected_history {
            Some(sequence) => self.items.iter().enumerate().position(|(i, _)| {
                self.index.stamp(i).and_then(|s| s.key.history_sequence()) == Some(sequence)
            }),
            None => legacy,
        };
        if let Some(index) =
            restored.filter(|&i| self.items.get(i).is_some_and(crate::content::previewable))
        {
            self.select(index, false);
        }
    }

    pub fn select(&mut self, idx: usize, force: bool) {
        let Some(stamp) = self.index.stamp(idx) else {
            return;
        };
        let token = self.index.token(idx);
        if self.selected != Some(token) {
            self.manual_preview = false;
            self.detail = ScrollHandle::new();
        }
        self.selected = Some(token);
        self.prefs.selected_history = stamp.key.history_sequence();
        if force {
            self.prefs.hidden = false;
            self.auto_hidden = false;
        }
    }
    pub fn toggle(&mut self) {
        if self.full {
            self.full = false;
            return;
        }
        self.prefs.hidden = !(self.prefs.hidden
            || self.auto_hidden
            || (!self.show_empty && self.selected.is_none()));
        self.show_empty = true;
        if self.selected.is_none()
            && let Some(i) = self.items.iter().rposition(crate::content::auto_preview)
        {
            self.select(i, false);
        }
        self.auto_hidden = false;
    }
}

pub struct Desktop {
    pub voice: crate::ui::Dictation,
    pub shell: crate::shell::Editor,
    pub selection_owner: Option<base::TextSelectionScopeId>,
    pub selecting_text: bool,
    pub demo: bool,
    pub commands: Commands,
    pub models: Vec<Route>,
    pub picker: crate::ui::ModelPicker,
    pub picker_buttons: Vec<(Menu, Bounds<Pixels>)>,
    pub startup: Option<Route>,
    pub marks: Vec<(char, Route)>,
    pub language: Language,
    pub paste_file_bytes: usize,
    pub paste_limit: Entity<InputState>,
    pub shortcuts: crate::shortcuts::Shortcuts,
    pub shortcut_menu: Option<crate::ui::ShortcutMenu>,
    pub key_filter: Entity<InputState>,
    pub pressed: HashSet<String>,
    pub(crate) navigation: Option<crate::ui::Navigation>,
    pub(crate) paging: Option<crate::ui::Paging>,
    _keys: Subscription,
    pub preview_focus: Option<Key>,
    pub fonts: [Entity<crate::ui::FontPicker>; 4],
    pub zoom_delta: f32,
    pub thumbnails: bool,
    pub viewer: Option<crate::ui::Viewer>,
    receipts: attachments::Receipts,
    settings_path: PathBuf,
    pub efforts: Vec<(Route, Vec<String>)>,
    pub layout: Layout,
    pub chats: BTreeMap<Key, Chat>,
    pub terminals: BTreeMap<Key, crate::ui::TerminalTab>,
    terminal_count: usize,
    pub projects: Vec<PathBuf>,
    pub branches: crate::ui::Branches,
    pub hidden_projects: HashSet<PathBuf>,
    deleting_project: Option<PathBuf>,
    pub temporary_root: Option<PathBuf>,
    deleting_temporary: HashSet<Key>,
    pub collapsed: HashSet<PathBuf>,
    pub aliases: HashMap<String, String>,
    pub current: Key,
    pub search: Entity<InputState>,
    pub rename: Entity<InputState>,
    pub menu: Option<(Menu, Point<Pixels>)>,
    pub text_menu: Option<(FocusHandle, Point<Pixels>)>,
    pub menu_index: usize,
    pub menu_project: Option<PathBuf>,
    pub drag: Option<Drag>,
    pub error: Option<String>,
    pub elapsed_tick: Option<Task<()>>,
    pub bounds: HashMap<Id, Transition<Rect>>,
    pub tab_motion: crate::ui::TabMotion,
    pub completion: crate::ui::Completion,
    pub spacing: HashMap<Key, Transition<f32>>,
    pub hint: Option<Transition<Rect>>,
    pub heights: HashMap<PathBuf, Transition<f32>>,
    pub tab_scroll: HashMap<Id, ScrollHandle>,
    pub project_scroll: ScrollHandle,
    pub viewport: Rect,
    pub history: Vec<Key>,
    pub position: usize,
    pub opened_menu: Instant,
    pub system_reduced: bool,
    pub reduced: bool,
    pub focus: FocusHandle,
    default_dir: PathBuf,
    next: Key,
    initial: Option<Saved>,
    loaded: bool,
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
        let thumbnails = initial.as_ref().is_none_or(|s| s.thumbnails);
        let paste_limit = cx.new(|cx| InputState::new(window, cx).default_value("4096"));
        let language = initial.as_ref().map(|s| s.language).unwrap_or_default();
        language.activate();
        let key_path = if demo {
            Some(path.with_file_name("desktop-demo-key_mapping.toml"))
        } else {
            crate::settings::config_dir().map(|dir| dir.join("key_mapping.toml"))
        };
        let shortcuts = crate::shortcuts::Shortcuts::new(key_path);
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
        cx.set_reduce_motion(system_reduced || reduced);
        let search = cx.new(|cx| InputState::new(window, cx));
        let rename = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&search, window, |this, _, ev, w, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                let q = this.search.read(cx).value();
                let key = this.chats.keys().copied().find(|k| this.matches(*k, &q));
                if let Some(k) = key {
                    this.activate(k, None, w, cx);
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
            } else {
                s.cancel();
                s.cancel_voice();
                s.pressed.clear();
                s.navigation = None;
                s.shortcuts.capture = None;
                s.shortcut_menu = None;
                s.menu = None;
                s.text_menu = None;
            }
            cx.notify();
        })
        .detach();
        cx.on_release(move |s, cx| {
            if s.loaded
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
            while let Ok(event) = events.recv().await {
                if view
                    .update_in(cx, |this, w, cx| {
                        this.receive(event, w, cx);
                        for _ in 0..24 {
                            let Ok(event) = events.try_recv() else { break };
                            this.receive(event, w, cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = view.update(cx, |this, cx| {
                this.error.get_or_insert_with(|| {
                    tr(
                        "服务连接已关闭，请重新启动客户端",
                        "Service disconnected. Restart the client.",
                    )
                    .into()
                });
                cx.notify();
            });
        })
        .detach();
        let mut this = Self {
            demo,
            commands,
            models: vec![],
            picker: Default::default(),
            picker_buttons: Vec::new(),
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
            thumbnails,
            paste_limit,
            key_filter,
            shortcut_menu: None,
            pressed: Default::default(),
            navigation: None,
            paging: None,
            _keys: keys,
            preview_focus: None,
            selection_owner: None,
            selecting_text: false,
            shortcuts,
            fonts: Self::font_pickers(fonts, window, cx),
            zoom_delta: 0.,
            receipts,
            viewer: None,
            language,
            efforts: vec![],
            layout: Layout::new(vec![]),
            chats: BTreeMap::new(),
            terminals: BTreeMap::new(),
            terminal_count: 0,
            projects: vec![],
            branches: Default::default(),
            hidden_projects: HashSet::new(),
            deleting_project: None,
            temporary_root: initial.as_ref().and_then(|s| s.temporary_root.clone()),
            deleting_temporary: HashSet::new(),
            collapsed: HashSet::new(),
            aliases: HashMap::new(),
            current: 0,
            search,
            rename,
            menu: None,
            text_menu: None,
            menu_index: 0,
            menu_project: None,
            drag: None,
            error: None,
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
            focus,
            default_dir: cwd,
            next: 1,
            initial,
            loaded: false,
            statuses,
        };
        this.error = this.shortcuts.error.clone();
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
                self.error = Some(format!(
                    "{}: {e}",
                    tr("语言设置保存失败", "Cannot save language")
                ));
                self.menu = None;
                return;
            }
        }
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
            if let Some(list) = &chat.list {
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
                self.error = Some(format!(
                    "{}: {e}",
                    tr("主题设置保存失败", "Cannot save theme")
                ));
                self.menu = None;
                return;
            }
        }
        crate::theme::apply(preset, cx);
    }
    fn snapshot(&self, cx: &App) -> Saved {
        let mut layout = self.layout.clone();
        for &key in self.terminals.keys() {
            layout.close(key);
        }
        let mut tabs = HashMap::new();
        let mut preview = HashMap::new();
        let mut settled = HashMap::new();
        for (&key, c) in &self.chats {
            if c.info.id.is_empty() {
                layout.close(key);
                continue;
            }
            if let Some(state) = c.settled {
                settled.insert(c.info.id.clone(), state);
            } else if c.editor.is_some() {
                tabs.insert(key, c.info.id.clone());
            }
            if c.prefs != Preview::default() {
                preview.insert(c.info.id.clone(), c.prefs);
            }
        }
        Saved {
            layout,
            tabs,
            settled,
            preview,
            projects: self.projects.clone(),
            temporary_root: self.temporary_root.clone(),
            hidden_projects: self.hidden_projects.clone(),
            collapsed: self.collapsed.clone(),
            voice: self.voice.settings(cx),
            terminal: self.shell.config(cx),
            aliases: self.aliases.clone(),
            reduced: self.reduced,
            language: self.language,
            theme: crate::theme::selected(cx),
            typography: crate::typography::current(cx).clone(),
            thumbnails: self.thumbnails,
            attachment_receipts: self.receipts.clone(),
        }
    }
    pub fn title(&self, key: Key) -> String {
        if let Some(tab) = self.terminals.get(&key) {
            return tab.title.clone();
        }
        let Some(c) = self.chats.get(&key) else {
            return tr("项目", "Projects").into();
        };
        let t = self.aliases.get(&c.info.id).unwrap_or(&c.info.title);
        if t.trim().is_empty() || t == e_server::storage::DEFAULT_CONVERSATION_TITLE {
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
        if q.trim().is_empty() {
            let chat = &self.chats[&key];
            return chat.settled.is_none() && !self.hidden_projects.contains(&chat.info.cwd);
        }
        let hay = format!(
            "{} {}",
            self.title(key),
            self.chats[&key].info.cwd.display()
        )
        .to_lowercase();
        q.split_whitespace()
            .all(|word| hay.contains(&word.to_lowercase()))
    }
    pub fn dispatch(&mut self, cmd: Command) -> bool {
        if let Err(e) = self.commands.try_send(cmd) {
            self.error = Some(format!("{}: {e}", tr("命令未发送", "Command not sent")));
            false
        } else {
            true
        }
    }
    fn insert(&mut self, key: Key, info: Session, prefs: Preview) {
        if !info.temporary && !self.projects.contains(&info.cwd) {
            self.projects.push(info.cwd.clone());
        }
        let status = self.statuses.get(&info.id).copied().unwrap_or_default();
        self.chats.insert(key, Chat::new(info, status, prefs));
    }
    fn list(&mut self, rows: Vec<Session>, w: &mut Window, cx: &mut Context<Self>) {
        let first = !self.loaded;
        self.loaded = true;
        let saved = self.initial.take();
        if let Some(s) = &saved {
            self.layout = s.layout.clone();
            self.next = s.tabs.keys().max().copied().unwrap_or_default() + 1;
            self.collapsed = s.collapsed.clone();
            self.aliases = s.aliases.clone();
            self.projects = s.projects.clone();
            self.hidden_projects = s.hidden_projects.clone();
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
        let mut known: HashSet<_> = self.chats.values().map(|c| c.info.id.clone()).collect();
        for info in rows {
            if !known.insert(info.id.clone()) {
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
            let prefs = saved
                .as_ref()
                .and_then(|s| s.preview.get(&info.id))
                .copied()
                .unwrap_or_default();
            let settlement = saved
                .as_ref()
                .and_then(|s| s.settled.get(&info.id))
                .copied();
            self.insert(key, info, prefs);
            self.chats.get_mut(&key).unwrap().settled = settlement;
            defaults.push(key);
        }
        if !first {
            return;
        }
        if self.demo && saved.is_none() {
            self.layout = Layout::new(defaults.into_iter().take(2).collect());
        }
        let keys: Vec<_> = self
            .layout
            .docks()
            .iter()
            .flat_map(|d| d.tabs.clone())
            .filter(|k| *k != 0)
            .collect();
        for k in keys {
            if self.chats.contains_key(&k) {
                self.attach(k, w, cx);
            } else {
                self.layout.close(k);
            }
        }
        let watches: Vec<_> = self
            .chats
            .iter()
            .filter_map(|(&k, c)| (c.settled == Some(Settlement::Watching)).then_some(k))
            .collect();
        for k in watches {
            if self.can_open() {
                self.attach(k, w, cx);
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
            && !self.hidden_projects.contains(&self.default_dir)
            && saved
                .as_ref()
                .is_none_or(|s| !s.tabs.is_empty() && s.projects.contains(&self.default_dir))
        {
            self.create(self.default_dir.clone(), None, w, cx);
        } else if self.current != 0 {
            self.history.push(self.current);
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
            self.error = Some(
                tr(
                    "模型目录尚未就绪，请刷新会话",
                    "Model catalog not ready. Refresh conversations.",
                )
                .into(),
            );
            return;
        };
        self.create_with_route(cwd, preferred, route, w, cx);
    }
    pub fn new_from_tab(&mut self, k: Key, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let chat = &self.chats[&k];
        let cwd = chat.info.cwd.clone();
        let target = self.startup.as_ref().unwrap_or_else(|| chat.route());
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
        if chat.info.temporary
            || !matches!(chat.status, Status::Idle | Status::Unread)
            || chat.decision.is_some()
            || chat.pending.is_some()
            || chat.queue_edit.is_some()
            || !chat.connected
        {
            return self.create_with_route(cwd, Some(dock), route, w, cx);
        }
        if self.project_busy(&cwd) || !self.dispatch(Command::Detach(k)) {
            return false;
        }
        let next = self.fresh_chat(cwd, route);
        self.layout.replace_tab(k, next);
        self.spacing.remove(&k);
        self.chats.get_mut(&k).unwrap().settled = Some(Settlement::Hidden);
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
        if self.project_busy(&cwd) || !self.can_open() {
            return false;
        }
        if cwd.as_os_str().is_empty()
            || self
                .chats
                .values()
                .any(|c| c.info.temporary && cwd.starts_with(&c.info.cwd))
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
                id: String::new(),
                title: String::new(),
                cwd,
                route,
            },
            Preview::default(),
        );
        k
    }
    pub fn new_terminal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.deleting_temporary.contains(&self.current) {
            self.error = Some(
                tr(
                    "正在删除临时工作区",
                    "Temporary workspace deletion in progress",
                )
                .into(),
            );
            return;
        }
        if !self.loaded {
            self.error = Some(tr("工作区尚未就绪", "Workspace not ready").into());
            return;
        }
        let key = self.alloc();
        let shell = self.shell.config(cx);
        self.terminal_count += 1;
        let tab = crate::ui::TerminalTab::new(
            shell,
            self.cwd(),
            self.demo.then(|| self.default_dir.clone()),
            self.terminal_count,
            cx,
        );
        self.layout
            .open_terminal(key, self.viewport, |k| self.terminals.contains_key(&k));
        self.terminals.insert(key, tab);
        self.tab_motion.open(key);
        self.activate(key, None, w, cx);
    }

    pub fn cwd(&self) -> PathBuf {
        if let Some(tab) = self.terminals.get(&self.current) {
            return tab.cwd.clone();
        }
        self.chats
            .get(&self.current)
            .map_or_else(|| self.default_dir.clone(), |c| c.info.cwd.clone())
    }
    fn can_open(&mut self) -> bool {
        if !self.loaded {
            self.error = Some(
                tr(
                    "会话列表尚未就绪，请稍后刷新",
                    "Conversation list not ready. Refresh later.",
                )
                .into(),
            );
            return false;
        }
        if self.chats.values().filter(|c| c.editor.is_some()).count()
            >= crate::port::MAX_OPEN_SESSIONS
        {
            self.error = Some(
                tr(
                    "打开的会话过多，请先关闭其他会话",
                    "Too many open conversations. Close one first.",
                )
                .into(),
            );
            return false;
        }
        true
    }
    fn attach(&mut self, key: Key, w: &mut Window, cx: &mut Context<Self>) {
        let edit = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 7)
                .submit_on_enter(true)
        });
        let mut selection = 0..0;
        cx.observe_in(&edit, w, move |this, editor, w, cx| {
            let next = editor.read(cx).selected_range();
            if next != selection {
                selection = next;
                this.refresh_completion(key, &editor, w, cx);
            }
        })
        .detach();
        cx.subscribe_in(&edit, w, move |this, editor, event, w, cx| {
            if matches!(event, InputEvent::Change | InputEvent::Blur)
                && let Some(chat) = this.chats.get_mut(&key)
            {
                chat.input_history.navigation = Default::default();
            }
            match event {
                InputEvent::Change => this.refresh_completion(key, editor, w, cx),
                InputEvent::Blur => {
                    if this.voice.active() == Some(key) {
                        this.cancel_voice();
                    }
                    this.dismiss_completion(key, cx);
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        let c = self.chats.get_mut(&key).unwrap();
        c.editor = Some(edit);
        c.composer_hint = self
            .shortcuts
            .composer_hint(c.status == Status::Working)
            .into();
        c.error = None;
        self.connect(key);
    }
    fn connect(&mut self, key: Key) {
        let s = &self.chats[&key].info;
        let cmd = Command::Attach {
            key,
            cwd: s.cwd.clone(),
            route: s.route.clone(),
            existing: (!s.id.is_empty()).then(|| s.id.clone()),
        };
        if !self.dispatch(cmd) {
            let c = self.chats.get_mut(&key).unwrap();
            if c.settled.is_some() {
                c.editor = None;
                c.settled = None;
            }
            c.error = Some(
                tr(
                    "连接请求未发送，请重新打开会话",
                    "Connection request failed. Reopen this conversation.",
                )
                .into(),
            );
        }
    }
    pub fn activate(&mut self, key: Key, dock: Option<Id>, w: &mut Window, cx: &mut Context<Self>) {
        zone!("Session.Activate");
        if self.deleting_temporary.contains(&key) {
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
        if self.terminals.contains_key(&key) {
            self.current = key;
        } else if key != 0 {
            let Some(c) = self.chats.get(&key) else {
                return;
            };
            let attach = c.editor.is_none();
            let restore = c.settled.is_some();
            let cwd = c.info.cwd.clone();
            if self.project_busy(&cwd) || (attach && !self.can_open()) {
                cx.notify();
                return;
            }
            #[cfg(feature = "tracy")]
            crate::profile::switch::begin(key, attach);
            if !self.search.read(cx).value().trim().is_empty() && self.hidden_projects.remove(&cwd)
            {
                self.collapsed.remove(&cwd);
            }
            if restore {
                self.reveal(key);
            }
            if attach {
                self.attach(key, w, cx);
            }
            if attach || restore {
                self.tab_motion.open(key);
            }
            if self.history.get(self.position) != Some(&key) {
                self.history.truncate(self.position + 1);
                self.history.push(key);
                self.position = self.history.len() - 1;
            }
            self.current = key;
        }
        self.layout.open(key, destination);
        if let Some(d) = self.layout.dock(self.layout.focused())
            && let Some(i) = d.tabs.iter().position(|k| *k == key)
        {
            self.tab_scroll.entry(d.id).or_default().scroll_to_item(i);
        }
        if let Some(editor) = self.chats.get(&key).and_then(|c| c.editor.as_ref()) {
            cx.focus_view(editor, w);
        } else {
            w.focus(&self.focus, cx);
        }
        self.menu = None;
        cx.notify();
    }
    pub fn sync_current(&mut self) {
        if let Some(d) = self.layout.dock(self.layout.focused())
            && d.active != 0
        {
            self.current = d.active;
        }
    }
    fn reveal(&mut self, k: Key) {
        let c = self.chats.get_mut(&k).unwrap();
        c.settled = None;
        self.collapsed.remove(c.info.group());
    }
    fn editing_queue(&mut self, k: Key) -> bool {
        if self.chats.get(&k).is_some_and(|c| c.queue_edit.is_some()) {
            self.error = Some(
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
    pub fn settle(&mut self, k: Key, w: &mut Window, cx: &mut Context<Self>) {
        if self.editing_queue(k) {
            return;
        }
        let Some(c) = self.chats.get_mut(&k) else {
            return;
        };
        if c.settled.is_some() || self.deleting_temporary.contains(&k) {
            return;
        }
        if c.info.temporary {
            if c.status.session_working()
                || self.voice.active() == Some(k)
                || c.decision.is_some()
                || c.pending.is_some()
                || !c.waiting.is_empty()
                || (c.editor.is_some() && c.error.is_none() && (!c.connected || !c.controller))
                || self
                    .terminals
                    .values()
                    .any(|tab| tab.cwd.starts_with(&c.info.cwd))
            {
                self.error = Some(
                    tr(
                        "请先停止任务、关闭相关终端并取得会话控制权，再删除临时会话",
                        "Stop work, close related terminals and take control before deleting this temporary session",
                    ).into(),
                );
                return;
            }
            let id = c.info.id.clone();
            if self.dispatch(Command::DeleteTemporary(k, id)) {
                self.deleting_temporary.insert(k);
                self.chats.get_mut(&k).unwrap().connected = false;
            }
            return;
        }
        if c.editor.is_none() {
            if c.status.session_working() {
                if self.can_open() {
                    self.chats.get_mut(&k).unwrap().settled = Some(Settlement::Watching);
                    self.attach(k, w, cx);
                }
            } else {
                c.settled = Some(Settlement::Hidden);
            }
        } else if c.status.session_working()
            || c.pending.is_some()
            || (!c.connected && c.error.is_none())
        {
            c.settled = Some(Settlement::Watching);
            self.remove_tab(k);
        } else if self.dispatch(Command::Detach(k)) {
            self.chats.get_mut(&k).unwrap().settled = Some(Settlement::Hidden);
            self.remove_tab(k);
            self.retire(k);
        }
    }
    pub fn request_close(&mut self, k: Key, w: &mut Window, cx: &mut Context<Self>) {
        if self.terminals.get(&k).is_some_and(|tab| tab.busy(cx)) {
            self.popup(Menu::ConfirmTerminal(k), w, cx);
        } else {
            self.close(k);
        }
    }

    pub fn close(&mut self, k: Key) {
        if self.terminals.contains_key(&k) {
            self.remove_tab(k);
            self.terminals.remove(&k);
            return;
        }
        if !self.chats.contains_key(&k)
            || self.deleting_temporary.contains(&k)
            || self.editing_queue(k)
            || !self.dispatch(Command::Detach(k))
        {
            return;
        }
        self.remove_tab(k);
        self.retire(k);
    }
    fn remove_tab(&mut self, k: Key) {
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
            c.flight = None;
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
        if let Some(mut c) = self.chats.remove(&k) {
            if !c.info.id.is_empty() {
                let next = self.alloc();
                c.editor = None;
                c.queue_edit = None;
                c.waiting.clear();
                c.connected = false;
                c.controller = false;
                c.pending = None;
                c.directory = None;
                c.context = None;
                c.last_answer = None;
                c.responding = false;
                c.timing_tools = false;
                c.items.clear();
                c.index = Index::default();
                c.rows.clear();
                c.gallery = Default::default();
                c.expanded.clear();
                c.list = None;
                c.previous_token = 0;
                c.selected = None;
                c.manual_preview = false;
                c.detail = ScrollHandle::new();
                c.attachments = Default::default();
                c.input_history = Default::default();
                c.sent_files.clear();
                c.decision = None;
                if c.status != Status::Blocked {
                    c.set_status(Status::Idle);
                }
                self.chats.insert(next, c);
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
        if self.voice.active() == Some(k) || self.deleting_temporary.contains(&k) {
            return;
        }
        let Some(c) = self.chats.get(&k) else { return };
        let Some(editor) = c.editor.clone() else {
            return;
        };
        let body = editor.read(cx).value();
        if (body.trim().is_empty() && c.attachments.files.is_empty()) || c.pending.is_some() {
            return;
        }
        let slash = body.trim_start().starts_with('/');
        if slash && !c.attachments.files.is_empty() {
            self.error = Some(
                tr(
                    "请移除附件后再执行命令",
                    "Remove attachments before running a command.",
                )
                .into(),
            );
            return;
        }
        let Some(text) = c.attachments.message(&body) else {
            self.error = Some(
                tr(
                    "请等待附件处理完成",
                    "Wait for attachments to finish importing.",
                )
                .into(),
            );
            return;
        };
        if slash && self.local_command(k, &text, w, cx) {
            return;
        }
        let c = self.chats.get_mut(&k).unwrap();
        if !c.controller || !c.connected || c.decision.is_some() {
            return;
        }
        let command = if slash {
            let Some(directory) = c.directory.clone() else {
                c.error = Some(
                    tr(
                        "命令不可用；原生命令和技能需要已激活的 Pi 会话",
                        "Native commands and skills require an active Pi conversation.",
                    )
                    .into(),
                );
                return;
            };
            Command::Native(k, text.clone(), directory, delivery)
        } else {
            Command::Send(k, text.clone(), c.route().clone(), delivery)
        };
        if self.dispatch(command) {
            let c = self.chats.get_mut(&k).unwrap();
            c.error = None;
            c.flight = (!slash && !cx.reduce_motion() && c.at_end())
                .then(|| crate::content::SendFlight::new(&text, &c.items));
            attachments::remember(&c.attachments, &text, &mut self.receipts, &mut c.sent_files);
            c.input_history.record(editor.read(cx), &c.attachments);
            c.pending = Some(text);
        }
    }
    fn receive(&mut self, e: Event, w: &mut Window, cx: &mut Context<Self>) {
        zone!("Desktop.Receive");
        use Event::*;
        match e {
            RefreshSessions => {
                self.dispatch(Command::List);
            }
            Sessions(rows) => self.list(rows, w, cx),
            Title(k, title) => {
                let old = self.title(k);
                if let Some(chat) = self.chats.get_mut(&k) {
                    self.aliases.remove(&chat.info.id);
                    if old != title && !self.reduced && !self.system_reduced {
                        chat.old_title = Some((old, Instant::now()));
                    }
                    chat.info.title = title;
                }
            }
            Refined(k, request, text) => self.refined(k, request, text, w, cx),
            PasteLimit(limit) => {
                self.paste_file_bytes = limit;
                self.paste_limit
                    .update(cx, |e, cx| e.set_value(limit.to_string(), w, cx));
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
                    self.error = Some(message);
                    if self.chats[&key].editor.is_some() {
                        self.connect(key);
                    }
                } else {
                    self.remove_tab(key);
                    let chat = self.chats.remove(&key).unwrap();
                    self.aliases.remove(&chat.info.id);
                    self.statuses.remove(&chat.info.id);
                    self.history.retain(|k| *k != key);
                    self.position = self.position.min(self.history.len().saturating_sub(1));
                }
            }
            ProjectDeleted(path, result) => self.project_deleted(path, result),
            Models(m) => {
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
            Error(None, msg) => self.error = Some(msg),
            Attached(k, mut info) => {
                if let Some(c) = self.chats.get_mut(&k) {
                    if info.title.trim().is_empty()
                        || info.title == e_server::storage::DEFAULT_CONVERSATION_TITLE
                    {
                        info.title.clone_from(&c.info.title);
                    }
                    if !c.connected {
                        c.flight = None;
                    }
                    info.temporary = c.info.temporary;
                    if c.info.cwd != info.cwd {
                        c.markdown.take();
                    }
                    c.info = info;
                    c.connected = true;
                    if !c.info.temporary && !self.projects.contains(&c.info.cwd) {
                        self.projects.push(c.info.cwd.clone());
                    }
                }
            }
            other => {
                let k = match &other {
                    Control(k, _)
                    | Directory(k, _)
                    | ContextUsage(k, _)
                    | Responding(k, _)
                    | State(k, _)
                    | Transcript(k, ..)
                    | Children(k, _)
                    | Decision(k, _)
                    | Route(k, _)
                    | Disconnected(k, _)
                    | Queue(k, _)
                    | Edited(k, _)
                    | Accepted(k)
                    | Rejected(k, ..)
                    | Error(Some(k), _) => *k,
                    _ => unreachable!(),
                };
                let Some(c) = self.chats.get_mut(&k) else {
                    return;
                };
                let watching = c.settled == Some(Settlement::Watching);
                let blocked = matches!(
                    other,
                    State(_, Status::Blocked) | Rejected(..) | Disconnected(..)
                );
                let finished =
                    matches!(other, State(_, Status::Idle | Status::Unread)) && c.pending.is_none();
                match other {
                    Control(_, b) => c.controller = b,
                    Children(_, rows) => c.children = rows,
                    Directory(_, directory) => c.directory = directory,
                    ContextUsage(_, usage) => c.context = usage,
                    Responding(_, responding) => c.responding = responding,
                    Route(_, route) => {
                        if c.selection.as_ref() == Some(&route) {
                            c.selection = None;
                        }
                        c.info.route = route;
                    }
                    State(_, s) => {
                        if (s == Status::Working) != (c.status == Status::Working) {
                            c.composer_hint =
                                self.shortcuts.composer_hint(s == Status::Working).into();
                        }
                        c.set_status(if c.status.session_working() && s == Status::Idle {
                            Status::Unread
                        } else {
                            s
                        });
                    }
                    Transcript(_, batch) => {
                        zone!("Session.ApplyTranscript");
                        let (origin, older, reset) = (batch.origin, batch.older, batch.reset());
                        let anchor = c.anchor();
                        let initial = c.index.view == 0;
                        let (first, inserted) = match c.index.apply(&mut c.items, batch) {
                            Applied::Ignore => return,
                            Applied::Resync(view) => {
                                let commands = self.commands.clone();
                                cx.spawn(async move |_, _| {
                                    let _ = commands.send(Command::Resync(k, view)).await;
                                })
                                .detach();
                                return;
                            }
                            Applied::Suffix(index) => {
                                if let Some(list) = &c.list {
                                    let row = c.rows.partition_point(|row| row.items.end <= index);
                                    if row < c.rows.len() {
                                        list.remeasure_items(row..row + 1);
                                        c.gallery.heights.remove(&row);
                                        c.gallery.dirty = true;
                                    }
                                }
                                return;
                            }
                            Applied::Changed {
                                first,
                                last_answer,
                                inserted,
                            } => {
                                c.last_answer = last_answer.map(|i| c.index.token(i));
                                (first, inserted)
                            }
                        };
                        if initial {
                            c.restore_selection();
                        }
                        if reset {
                            #[cfg(feature = "tracy")]
                            crate::profile::switch::snapshot(k);
                        }
                        // A single UI update can drain both a snapshot and live changes.
                        c.history_pending |= origin == TranscriptOrigin::History;
                        if (c.info.title.is_empty()
                            || c.info.title == "新会话"
                            || c.info.title == e_server::storage::DEFAULT_CONVERSATION_TITLE)
                            && let Some(Item::User(text)) =
                                c.items.iter().find(|i| matches!(i, Item::User(_)))
                        {
                            c.info.title = text
                                .lines()
                                .next()
                                .unwrap_or_default()
                                .chars()
                                .take(48)
                                .collect();
                        }
                        let timing_tools = c.items.iter().any(
                            |item| matches!(item, Item::Tool { timing, .. } if timing.active()),
                        );
                        if timing_tools && !c.timing_tools {
                            self.elapsed_tick = None;
                        }
                        c.timing_tools = timing_tools;
                        let latest = c.items.iter().rposition(crate::content::auto_preview);
                        if origin == TranscriptOrigin::Live
                            && let Some(index) = latest
                            && inserted.iter().any(|range| range.contains(&index))
                        {
                            c.select(index, false);
                        }
                        if !c
                            .selected_index()
                            .and_then(|i| c.items.get(i))
                            .is_some_and(crate::content::previewable)
                        {
                            c.manual_preview = false;
                            c.selected = None;
                            c.prefs.selected_history = None;
                            c.detail = ScrollHandle::new();
                            if let Some(index) = latest {
                                c.select(index, false);
                            }
                        }
                        if reset || first == 0 {
                            let visible: HashSet<_> = c
                                .items
                                .iter()
                                .filter_map(|item| match item {
                                    Item::User(text) => {
                                        attachments::split(text).map(|(_, mapping)| mapping)
                                    }
                                    _ => None,
                                })
                                .collect();
                            c.sent_files.retain(|mapping, cards| {
                                visible.contains(mapping.as_str()) && (!reset || !cards.is_empty())
                            });
                        }
                        for i in inserted.into_iter().flatten() {
                            let Item::User(text) = &c.items[i] else {
                                continue;
                            };
                            let source = c.index.source(i);
                            let Some((_, mapping)) = attachments::split(text) else {
                                continue;
                            };
                            if c.sent_files.contains_key(mapping) {
                                continue;
                            }
                            let Some(lines) = attachments::receipt(mapping, &self.receipts) else {
                                continue;
                            };
                            let lines = lines.to_vec();
                            let mapping = mapping.to_owned();
                            c.sent_files.insert(mapping.clone(), vec![]);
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
                                        && c.index.current(source).is_some()
                                    {
                                        c.sent_files.insert(mapping, cards);
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                        }
                        let evicted = c.gallery.sync(k, &c.items, &c.index, &c.info.cwd, w, cx);
                        c.older = older;
                        c.update_rows(
                            first,
                            anchor,
                            origin == TranscriptOrigin::History,
                            w.viewport_size().height,
                        );
                        c.invalidate_images(&evicted);
                    }
                    Decision(_, d) => c.decision = d,
                    Queue(_, rows) => c.waiting = rows,
                    Edited(_, result) => {
                        if let Some(edit) = &mut c.queue_edit {
                            edit.saving = false;
                            match result {
                                Err(error) => edit.error = Some(error),
                                Ok(saved) if edit.editor.read(cx).value().as_ref() == saved => {
                                    c.queue_edit = None;
                                }
                                Ok(saved) => {
                                    if let Some(row) = c.waiting.iter().find(|row| {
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
                    Accepted(_) => {
                        if let Some(text) = c.pending.take()
                            && let Some(edit) = &c.editor
                            && c.attachments.message(&edit.read(cx).value()).as_ref() == Some(&text)
                        {
                            c.attachments = Default::default();
                            edit.update(cx, |e, cx| e.set_value("", w, cx));
                        }
                    }
                    Rejected(_, text, err) => {
                        c.flight = None;
                        c.error = Some(err);
                        if c.pending.as_ref() == Some(&text) {
                            c.pending = None;
                        }
                    }
                    Disconnected(_, err) => {
                        c.children.clear();
                        c.waiting.clear();
                        if let Some(edit) = &mut c.queue_edit {
                            edit.saving = false;
                        }
                        c.flight = None;
                        c.error = Some(err);
                        c.pending = None;
                        c.decision = None;
                        c.controller = false;
                        c.connected = false;
                        c.responding = false;
                        c.timing_tools = false;
                        for item in &mut c.items {
                            if let Item::Tool { timing, .. } = item
                                && timing.active()
                            {
                                *timing = Default::default();
                            }
                        }
                        c.directory = None;
                        c.set_status(Status::Blocked);
                    }
                    Error(_, msg) => c.error = Some(msg),
                    _ => unreachable!(),
                }
                if watching && (blocked || finished) {
                    if blocked {
                        c.set_status(Status::Blocked);
                        if let Some(error) = &c.error {
                            self.error = Some(error.clone());
                        }
                    }
                    if self.dispatch(Command::Detach(k)) {
                        if blocked {
                            self.reveal(k);
                        } else {
                            self.chats.get_mut(&k).unwrap().settled = Some(Settlement::Hidden);
                        }
                        self.retire(k);
                    } else {
                        self.reveal(k);
                        self.retire(k);
                    }
                }
            }
        }
    }
}
