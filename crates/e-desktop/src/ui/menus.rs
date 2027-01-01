use super::*;
use crate::{
    desktop::{ChatClose, PanelPlace, PanelTab},
    port::{EndFence, same_model},
};
mod context;
pub(super) use context::text_context;
pub(crate) use context::{ContextMenu, Entry};
mod fonts;
mod keyboard;
mod models;
mod settings;
mod setup;
use e_native_ui::components::{
    popup::{MenuMark, PopupOption, menu_option, options_popup},
    shortcut::menu_label,
};
use e_runtime::{BackendId, PermissionLevel, shared_session::Route};
pub(crate) use fonts::FontPicker;
pub(crate) use models::ModelPicker;
pub(crate) use settings::{SettingsView, ShortcutMenu};
use std::{cell::Cell, rc::Rc};
use yummy_gpui::kit::{base::ElementExt, component::native_menu::NativeMenu};

const PERMISSION_LEVELS: [PermissionLevel; 3] = [
    PermissionLevel::Full,
    PermissionLevel::Automatic,
    PermissionLevel::Manual,
];

fn activity_mode_label(compact: bool) -> &'static str {
    if compact {
        tr("精简（实验性）", "Compact (Experimental)")
    } else {
        tr("标准", "Standard")
    }
}

pub(super) fn permission_label(level: PermissionLevel) -> &'static str {
    match level {
        PermissionLevel::Full => tr("完全访问", "Full access"),
        PermissionLevel::Automatic => tr("自动审批（实验性）", "Automatic (Experimental)"),
        PermissionLevel::Manual => tr("手动审批（实验性）", "Manual (Experimental)"),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Menu {
    Bot,
    ProjectMemory,
    Settings,
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    DesktopUpdate,
    UsageStatistics,
    Setup,
    File,
    Edit,
    Context,
    View,
    Help,
    Dock(Id),
    History(HistoryKind),
    ConfirmDelete(usize),
    ConfirmTerminal(Key),
    ConfirmAction(Key, Key),
    WorkspaceActions(Key, usize),
    ConfirmChatPanels(Key, ChatClose),
    ConfirmForceEnd(Key, EndFence),
    ConfirmText(Key, e_runtime::prompt_queue::PromptDelivery),
    ConfirmWithdrawal(Key, e_runtime::shared_session::WithdrawalReview),
    SessionPanels(Key),
    ReturnPanel(Key),
    RemoteModels(Key, bool),
    Models(Key),
    Effort(Key),
    Permissions(Key),
    Rename(Key),
}
impl Menu {
    pub(super) fn picker_key(self) -> Option<Key> {
        match self {
            Self::Models(k) | Self::Effort(k) | Self::Permissions(k) | Self::RemoteModels(k, _) => {
                Some(k)
            }
            _ => None,
        }
    }

    fn title_bar(self) -> bool {
        matches!(self, Self::File | Self::Edit | Self::View | Self::Help)
    }
}

#[derive(Clone)]
enum Op {
    Add,
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    RestartUpdate(crate::update::RestartMode),
    UsageStatistics,
    New,
    Terminal(PanelPlace),
    StopTerminal(Key),
    WorkspaceAction(Key, Key, bool),
    ActionOutput(Key, Key),
    StopChatPanels(Key, ChatClose),
    RequestForceEnd(Key),
    SendText(Key, e_runtime::prompt_queue::PromptDelivery),
    WithdrawAll(Key, e_runtime::shared_session::WithdrawalReview),
    ForceEnd(Key, EndFence),
    SelectPanel(Key, PanelTab),
    SizePanels(Key, bool),
    ReturnPanel(Key, Key),
    Refresh,
    Rename(Key),
    AutoName(Key),
    Copy(Key),
    Close(Key),
    Search,
    Side,
    Preview(Key),
    Reset,
    Max(Id),
    Fold(Id),
    Split(Id, Zone),
    Model(Key, Route),
    Effort(Key, Option<String>),
    Permission(Key, Option<PermissionLevel>),
    Apply,
    Hide,
    HiddenProjects,
    ConfirmDelete,
    Delete,
    Cancel,
}

impl Op {
    fn checked(&self, s: &Desktop) -> bool {
        match self {
            Self::SelectPanel(k, tab) => s.chats.get(k).is_some_and(|c| c.panels.active == *tab),
            Self::Permission(k, value) => s.chats.get(k).is_some_and(|chat| {
                chat.session
                    .permissions
                    .is_some_and(|p| p.session == *value)
            }),
            Self::Model(k, route) => same_model(s.chats[k].route(), route),
            Self::Effort(k, value) => {
                s.chats[k]
                    .route()
                    .model
                    .as_ref()
                    .and_then(|m| m.reasoning_effort.as_ref())
                    == value.as_ref()
            }
            _ => false,
        }
    }
    fn row(&self, label: String, s: &Desktop, w: &Window, cx: &App) -> PopupOption {
        let mark = if self.checked(s) {
            MenuMark::Checked
        } else {
            match self {
                Self::Add => MenuMark::Icon(Glyph::Folder),
                Self::UsageStatistics => MenuMark::Icon(Glyph::ChartNoAxesColumn),
                Self::New => MenuMark::Icon(Glyph::Plus),
                Self::Terminal(_)
                | Self::ActionOutput(..)
                | Self::SelectPanel(_, PanelTab::Instance(_)) => MenuMark::Icon(Glyph::Terminal),
                Self::Search => MenuMark::Icon(Glyph::Search),
                Self::Side => MenuMark::Icon(Glyph::PanelLeft),
                Self::Hide => MenuMark::Icon(Glyph::EyeOff),
                Self::ConfirmDelete
                | Self::Delete
                | Self::StopTerminal(_)
                | Self::StopChatPanels(..)
                | Self::WithdrawAll(..)
                | Self::ForceEnd(..) => MenuMark::Destructive,
                _ => MenuMark::Plain,
            }
        };
        menu_option(label, self.shortcut(s).as_deref(), mark, w, cx)
    }
    fn shortcut(&self, s: &Desktop) -> Option<String> {
        use e_frontend::key_mapping::Action as A;
        let action = match self {
            Self::New => A::NewConversation,
            Self::Terminal(PanelPlace::Conversation(_)) => A::NewTerminal,
            Self::Terminal(PanelPlace::Dock) => A::NewDockTerminal,
            Self::Close(k) if s.shortcut_row_action(*k).is_none() => A::CloseTab,
            Self::Search => A::Search,
            Self::Side => A::ToggleSidebar,
            Self::Preview(_) => A::TogglePreview,
            _ => return None,
        };
        (!s.shortcuts
            .active
            .bindings(e_frontend::key_mapping::Scope::Global, action)
            .is_empty())
        .then(|| s.shortcuts.hint(action))
    }
}

use super::conversation::TOOL_HEIGHT as PICKER_HEIGHT;

pub(super) fn picker_button(
    w: &mut Window,
    cx: &Cx,
    id: impl Into<ElementId>,
    menu: Menu,
) -> Stateful<Div> {
    let follow = cx.listener(move |s, bounds: &Bounds<Pixels>, _, cx| {
        s.picker_buttons.push((menu, *bounds));
        if let Some((active, point)) = &mut s.menu
            && *active == menu
            && *point != bounds.origin
        {
            *point = bounds.origin;
            cx.notify();
        }
    });
    conversation::composer_button(w, cx, id)
        .flex_shrink_1()
        .min_w_0()
        .on_prepaint(move |bounds, w, cx| follow(&bounds, w, cx))
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
        .on_click(click(cx, move |s, w, cx| {
            if s.active_menu() == Some(menu) {
                s.dismiss_menu(w, cx);
            } else {
                s.open_picker(menu, w, cx);
            }
        }))
}

impl Desktop {
    pub(super) fn title_button(
        &self,
        menu: Menu,
        trigger: Stateful<Div>,
        id: usize,
        w: &mut Window,
        cx: &Cx,
    ) -> Stateful<Div> {
        let colors = crate::theme::colors(cx);
        let active = self.active_menu().filter(|m| m.title_bar());
        let anchor = Rc::new(Cell::new(Point::default()));
        let measured = anchor.clone();
        let switch = cx.listener(move |s, point: &Point<Pixels>, _, cx| {
            if !s.devices.reviewing() && s.active_menu().is_some_and(|m| m.title_bar() && m != menu)
            {
                // Keep the original open time so switching doesn't restart the fade.
                s.menu = Some((menu, *point));
                s.menu_index = 0;
                cx.notify();
            }
        });
        let t = effects::fade(("title-active", id), active == Some(menu), 140., w, cx);
        trigger
            .when(t > 0., |b| {
                b.bg(rgb(colors.active).opacity(t)).text_color(mix(
                    colors.text_secondary,
                    colors.text,
                    t,
                ))
            })
            .capture_any_mouse_down(|_, w, _| w.prevent_default())
            .on_click(click(cx, move |s, w, cx| {
                s.popup_at(menu, anchor.get(), w, cx)
            }))
            .child(
                canvas(
                    move |bounds, _, _| measured.set(bounds.bottom_left()),
                    move |bounds, _, w, _| {
                        if menu.title_bar() && active.is_some() && active != Some(menu) {
                            // The open popup's dismissal layer occludes the title bar.
                            w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                                if phase == DispatchPhase::Capture && bounds.contains(&e.position) {
                                    switch(&bounds.bottom_left(), w, cx);
                                }
                            });
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    #[cfg(target_os = "macos")]
    pub(super) fn native_menu_actions(
        &self,
        root: Stateful<Div>,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        use crate::macos as mac;
        let root = root
            .on_action(|_: &mac::Minimize, w, _| w.minimize_window())
            .on_action(|_: &mac::ZoomWindow, w, _| w.zoom_window())
            .on_action(|_: &mac::FullScreen, w, _| w.toggle_fullscreen())
            .on_modifiers_changed(cx.listener(|s, e: &ModifiersChangedEvent, _, _| {
                // AppKit can omit key-up for a Command equivalent.
                if !e.modifiers.platform {
                    s.pressed.retain(|key| !key.starts_with("cmd-"));
                }
            }));
        if self.active_menu().is_some()
            || self.devices.open()
            || self.drag.is_some()
            || self.viewer.is_some()
            || self.composing(w, cx)
        {
            return root;
        }
        let root = root
            .on_action(cx.listener(|s, _: &mac::Help, w, cx| {
                s.popup_at(Menu::Help, point(px(12.), px(s.viewport.y)), w, cx)
            }))
            .when(self.current != 0, |root| {
                root.on_action(cx.listener(|s, _: &mac::CloseTab, w, cx| {
                    s.close_shortcut(s.current, w, cx);
                    cx.notify();
                }))
            });
        if self
            .chats
            .get(&self.current)
            .is_some_and(|c| c.blocks_shortcuts())
        {
            return root;
        }
        root.on_action(cx.listener(|s, _: &mac::Settings, w, cx| s.popup(Menu::Settings, w, cx)))
            .on_action(cx.listener(|s, _: &mac::NewConversation, w, cx| s.execute(Op::New, w, cx)))
            .on_action(cx.listener(|s, _: &mac::AddProject, w, cx| s.execute(Op::Add, w, cx)))
            .on_action(cx.listener(|s, _: &mac::Search, w, cx| s.execute(Op::Search, w, cx)))
            .on_action(cx.listener(|s, _: &mac::ToggleSidebar, w, cx| s.execute(Op::Side, w, cx)))
            .on_action(cx.listener(|s, _: &mac::ZoomIn, _, cx| s.zoom(1, cx)))
            .on_action(cx.listener(|s, _: &mac::ZoomOut, _, cx| s.zoom(-1, cx)))
            .on_action(cx.listener(|s, _: &mac::ResetZoom, _, cx| s.zoom(0, cx)))
    }

    pub(super) fn choose(&mut self, attachment: Option<Key>, w: &mut Window, cx: &mut Cx) {
        let files = attachment.is_some();
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories: !files,
            multiple: files,
            prompt: Some(
                if files {
                    tr("添加附件", "Attach files")
                } else {
                    tr("添加项目", "Add project")
                }
                .into(),
            ),
        });
        cx.spawn_in(w, async move |view, cx| {
            let Ok(result) = pick.await else { return };
            let _ = view.update_in(cx, |s, w, cx| {
                match result {
                    Ok(Some(paths)) => {
                        if let Some(key) = attachment {
                            if s.chats.contains_key(&key) {
                                s.import_paths(key, paths, w, cx);
                            }
                        } else if let Some(path) = paths.into_iter().next() {
                            if s.hidden_projects.contains_key(&path) {
                                s.restore_project(&path, cx);
                            } else {
                                s.create(path, None, w, cx);
                                if s.devices.data.host.listening.is_some() {
                                    s.register_local_projects();
                                }
                            }
                        }
                    }
                    Err(e) => s.local_error(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn open_picker(&mut self, menu: Menu, w: &mut Window, cx: &mut Cx) {
        if let Some((_, bounds)) = self.picker_buttons.iter().find(|(m, _)| *m == menu) {
            self.popup_at(menu, bounds.origin, w, cx);
            return;
        }
        // Narrow composers can hide the effort button while its shortcut remains available.
        let area = self
            .layout
            .geometry(self.viewport)
            .docks
            .into_iter()
            .find(|(id, _)| *id == self.layout.focused())
            .map_or(self.viewport, |(_, area)| area);
        self.popup_at(
            menu,
            point(px(area.x + 24.), px(area.y + area.h - 56.)),
            w,
            cx,
        );
    }
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn open_update_menu(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        if self.active_menu() == Some(Menu::Settings)
            && (self.prompts.pending.is_some() || self.prompts.dirty(cx))
        {
            self.dismiss_menu(w, cx);
            return false;
        }
        self.popup(Menu::DesktopUpdate, w, cx);
        true
    }

    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn update_menu_open(&self) -> bool {
        matches!(self.menu, Some((Menu::DesktopUpdate, _)))
    }

    pub(crate) fn popup(&mut self, m: Menu, w: &mut Window, cx: &mut Cx) {
        self.popup_at(m, w.mouse_position(), w, cx);
    }
    pub(crate) fn popup_at(&mut self, m: Menu, anchor: Point<Pixels>, w: &mut Window, cx: &mut Cx) {
        if let Some(k) = m.picker_key()
            && self
                .chats
                .get(&k)
                .is_some_and(|chat| chat.session.observing())
        {
            return;
        }
        let m = match m {
            Menu::Models(k) | Menu::Effort(k) if self.remote_workspace(k).is_some() => {
                Menu::RemoteModels(k, matches!(m, Menu::Effort(_)))
            }
            Menu::Rename(k) | Menu::Permissions(k) if self.remote_workspace(k).is_some() => return,
            _ => m,
        };
        self.menu_terminal_focus = self
            .focused_terminal(w, cx)
            .or(self.menu_terminal_focus)
            .or_else(|| {
                let active = self.active_terminal()?;
                match m {
                    Menu::ReturnPanel(key) | Menu::ConfirmTerminal(key) if key == active => {
                        Some(active)
                    }
                    Menu::SessionPanels(chat)
                        if self.panel_place(active) == Some(PanelPlace::Conversation(chat)) =>
                    {
                        Some(active)
                    }
                    _ => None,
                }
            });
        self.menu_project = match m {
            Menu::ConfirmDelete(i) => self.projects.get(i).cloned(),
            _ => None,
        };
        if m == Menu::Settings {
            self.settings_view
                .reset(self.language, self.shell.shell, w, cx);
            self.prompts.saved = None;
            self.prompts.error = None;
            self.prompts.discard = false;
            self.prompts.preview = false;
            self.dispatch(Command::ReadPermissions);
            self.memory_preference(e_runtime::project_memory::Preference::Read);
            self.shortcut_menu = None;
            self.shortcuts.capture = None;
            self.voice.mirror_expanded = false;
            self.paste_limit_dirty = false;
            self.paste_limit_error = None;
            self.paste_limit.update(cx, |field, cx| {
                field.set_value(self.paste_file_bytes.to_string(), w, cx)
            });
        }
        let return_to_editor = m.picker_key().is_some_and(|k| {
            if self.active_menu().and_then(Menu::picker_key) == Some(k) {
                self.picker.return_to_editor
            } else {
                self.chats
                    .get(&k)
                    .and_then(|c| c.composer.editor.as_ref())
                    .is_some_and(|e| e.read(cx).focus_handle(cx).is_focused(w))
            }
        });
        if let Menu::Models(k) = m {
            let Some(chat) = self.chats.get(&k) else {
                return;
            };
            self.picker = ModelPicker::open(&self.models, chat.route());
        }
        self.menu_index = if matches!(m, Menu::ConfirmText(..)) {
            1
        } else if matches!(
            m,
            Menu::Effort(_) | Menu::Permissions(_) | Menu::RemoteModels(..)
        ) {
            self.options(m, cx)
                .iter()
                .position(|(_, op)| op.checked(self))
                .unwrap_or(0)
        } else {
            0
        };
        if matches!(m, Menu::Effort(_)) {
            self.picker = ModelPicker::default();
            self.picker.models_scroll.scroll_to_item(self.menu_index);
        }
        self.picker.return_to_editor = return_to_editor;
        self.menu = Some((m, anchor));
        cx.notify();
        self.opened_menu = Instant::now();
        if let Menu::Rename(key) = m {
            let title = self.title(key);
            self.rename.update(cx, |e, cx| {
                e.set_value(title, w, cx);
                e.focus(w, cx);
            });
        } else {
            w.focus(&self.focus, cx);
        }
    }
    pub(crate) fn apply_name(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some((Menu::Rename(k), _)) = self.menu {
            let name = self.rename.read(cx).value().trim().to_owned();
            if name.is_empty() {
                return;
            }
            self.dispatch(Command::Rename(k, Some(name)));
            self.menu = None;
            w.focus(&self.focus, cx);
            cx.notify();
        }
    }
    pub(super) fn sidebar(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(d) = self
            .layout
            .docks()
            .into_iter()
            .find(|d| d.tabs.contains(&0))
        else {
            return;
        };
        if d.active != 0
            || d.folded.is_some()
            || self.layout.maximized().is_some_and(|id| id != d.id)
        {
            self.activate(0, None, w, cx);
        } else if d.tabs.len() > 1 || self.viewport.w < 660. {
            if let Some(k) = d
                .tabs
                .iter()
                .copied()
                .find(|k| *k != 0)
                .or((self.current != 0).then_some(self.current))
            {
                self.activate(k, None, w, cx);
            }
        } else {
            let id = d.id;
            self.layout.toggle_fold(id);
            self.sync_current();
        }
    }
    pub(super) fn active_menu(&self) -> Option<Menu> {
        if self.context_menu.is_some() {
            Some(Menu::Context)
        } else {
            self.menu.map(|(menu, _)| menu)
        }
    }
    pub(super) fn open_voice_settings(&mut self, w: &mut Window, cx: &mut Cx) {
        self.popup(Menu::Settings, w, cx);
        self.select_settings_page(settings::VOICE, w, cx);
    }
    fn select_settings_page(&mut self, page: usize, w: &mut Window, cx: &mut Cx) {
        if page != self.menu_index {
            self.apply_paste_limit(cx);
            self.settings_view.reset_content();
            self.voice.clear_key(w, cx);
            self.voice.mirror_expanded = false;
        }
        self.settings_view.clear_search(w, cx);
        self.settings_view.fold_appearance = false;
        self.menu_index = page;
        self.prompts.discard = false;
        if page == settings::PROMPTS && self.prompts.saved.is_none() {
            self.dispatch(Command::ReadPrompts);
        }
    }
    pub(super) fn dismiss_menu(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.active_menu() == Some(Menu::ProjectMemory) {
            if self.memory_sheet.is_some() {
                return self.close_project_memory(w, cx);
            }
        }
        if self.active_menu() == Some(Menu::Bot) {
            self.bot_ui.sheet = None;
        }
        if self.active_menu() == Some(Menu::UsageStatistics) {
            self.statistics = None;
        }
        if self.active_menu() == Some(Menu::Settings) {
            self.apply_paste_limit(cx);
            self.voice.clear_key(w, cx);
            if self.prompts.pending.is_some() {
                return;
            }
            if self.prompts.dirty(cx) {
                self.settings_view.clear_search(w, cx);
                self.menu_index = settings::PROMPTS;
                self.prompts.discard = !self.prompts.discard;
                w.focus(&self.focus, cx);
                cx.notify();
                return;
            }
        }
        self.shortcut_menu = None;
        self.shortcuts.capture = None;
        if let Some(Menu::ConfirmText(k, _)) = self.active_menu() {
            self.menu = None;
            if self.current == k
                && let Some(editor) = self.chats.get(&k).and_then(|c| c.input_editor())
            {
                cx.focus_view(editor, w);
            }
        } else if let Some(k) = self.active_menu().and_then(Menu::picker_key) {
            self.menu = None;
            if self.picker.return_to_editor
                && self.focus.is_focused(w)
                && self.current == k
                && let Some(editor) = self.chats.get(&k).and_then(|c| c.input_editor())
            {
                cx.focus_view(editor, w);
            }
        } else {
            self.menu = None;
            self.restore_menu_focus(w, cx);
        }
        cx.notify();
    }

    fn restore_menu_focus(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(key) = self.menu_terminal_focus.take()
            && self.active_terminal() == Some(key)
        {
            w.focus(&self.panels[&key].focus(cx), cx);
        } else {
            w.focus(&self.focus, cx);
        }
    }

    pub(crate) fn cancel_force_end_confirmation(&mut self, key: Key, w: &mut Window, cx: &mut Cx) {
        if matches!(self.active_menu(), Some(Menu::ConfirmForceEnd(target, _)) if key == target) {
            self.dismiss_menu(w, cx);
        }
    }

    pub(crate) fn request_force_end(&mut self, key: Key, w: &mut Window, cx: &mut Cx) {
        if let Some(fence) = self.chats.get(&key).and_then(|chat| chat.can_force_end()) {
            self.popup(Menu::ConfirmForceEnd(key, fence), w, cx);
        }
    }

    fn execute(&mut self, op: Op, w: &mut Window, cx: &mut Cx) {
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        if let Op::RestartUpdate(mode) = op {
            self.restart_for_update(mode, w, cx);
            return;
        }
        if matches!(self.active_menu(), Some(Menu::ConfirmText(..))) {
            self.dismiss_menu(w, cx);
            if matches!(op, Op::Cancel) {
                return;
            }
        }
        if matches!(op, Op::Model(..) | Op::Effort(..) | Op::Permission(..)) {
            self.dismiss_menu(w, cx);
        }
        if matches!(op, Op::Apply) {
            self.apply_name(w, cx);
            return;
        }
        let anchor = self
            .menu
            .take()
            .map_or_else(|| w.mouse_position(), |(_, p)| p);
        match op {
            Op::HiddenProjects => self.open_history(None, anchor.y, w, cx),
            Op::Hide | Op::ConfirmDelete | Op::Delete => {
                // The project index can be replaced while either surface is open.
                if let Some(path) = self.menu_project.take()
                    && let Some(i) = self.projects.iter().position(|p| p == &path)
                {
                    match op {
                        Op::Hide => self.hide_project(path, cx),
                        Op::ConfirmDelete => self.popup_at(Menu::ConfirmDelete(i), anchor, w, cx),
                        Op::Delete => self.delete_project_history(path, cx),
                        _ => unreachable!(),
                    }
                }
            }
            Op::Cancel => self.restore_menu_focus(w, cx),
            Op::UsageStatistics => self.open_statistics(None, w, cx),
            Op::Add => self.choose(None, w, cx),
            Op::New => {
                if let Some(workspace) = self.remote_workspace(self.current).cloned() {
                    self.new_remote(&workspace, None, w, cx);
                } else {
                    self.create(self.cwd(), None, w, cx)
                }
            }
            Op::Terminal(place) => self.new_terminal(place, w, cx),
            Op::StopTerminal(k) => self.close_panel(k, w, cx),
            Op::WorkspaceAction(chat, id, confirmed) => {
                self.restore_menu_focus(w, cx);
                self.invoke_action(chat, id, confirmed, w, cx);
            }
            Op::ActionOutput(chat, key) => self.show_action_output(chat, key, w, cx),
            Op::StopChatPanels(k, how) => self.confirm_close_chat(k, how, w, cx),
            Op::SendText(k, delivery) => self.submit_draft(k, delivery, true, w, cx),
            Op::WithdrawAll(k, review) => {
                self.dispatch(Command::WithdrawAll(k, review));
                self.restore_menu_focus(w, cx);
            }
            Op::RequestForceEnd(k) => self.request_force_end(k, w, cx),
            Op::ForceEnd(k, fence) => {
                self.restore_menu_focus(w, cx);
                if self.chats.get(&k).and_then(|chat| chat.can_force_end()) == Some(fence)
                    && self.dispatch(Command::ForceEnd(k, fence))
                {
                    self.chats.get_mut(&k).unwrap().session.stopping = true;
                }
            }
            Op::SelectPanel(k, tab) => self.select_panel(k, tab, w, cx),
            Op::SizePanels(k, full) => self.toggle_panel_size(k, full, w, cx),
            Op::ReturnPanel(key, chat) => {
                if self.panel_place(key) == Some(PanelPlace::Dock) {
                    self.move_panel(key, PanelPlace::Conversation(chat), w, cx);
                }
            }
            Op::Refresh => {
                self.dispatch(Command::List);
                self.refresh_remote(cx);
            }
            Op::Rename(k) => {
                if self.bot_profile(k).is_some() {
                    return self.open_bot_profile(k, false, w, cx);
                }
                if !self.chats.contains_key(&k) {
                    return;
                }
                if self
                    .chats
                    .get(&k)
                    .is_some_and(|chat| !chat.session.connected)
                {
                    self.activate(k, None, w, cx);
                }
                self.popup(Menu::Rename(k), w, cx);
            }
            Op::AutoName(k) => {
                self.dispatch(Command::Rename(k, None));
            }
            Op::Copy(k) => {
                let Some(chat) = self.chats.get(&k) else {
                    return;
                };
                let text = chat
                    .transcript
                    .items
                    .iter()
                    .filter(|item| {
                        !self.mask_sensitive_previews || !crate::content::protected(item)
                    })
                    .map(crate::content::text)
                    .collect::<Vec<_>>()
                    .join("\n\n");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            Op::Search => {
                self.activate(0, None, w, cx);
                cx.focus_view(&self.search, w);
            }
            Op::Close(k) => self.request_close(k, w, cx),
            Op::Side => self.sidebar(w, cx),
            Op::Preview(k) => self.toggle_panel_area(k, w, cx),
            Op::Reset => {
                let keys = self
                    .layout
                    .docks()
                    .iter()
                    .flat_map(|d| d.tabs.iter().copied())
                    .collect();
                self.layout = Layout::new(keys);
                if self.current != 0 {
                    self.layout.open(self.current, None);
                }
            }
            Op::Max(id) => self.layout.toggle_max(id),
            Op::Fold(id) => {
                self.layout.toggle_fold(id);
                self.sync_current();
            }
            Op::Split(id, zone) => {
                if let Some(d) = self.layout.dock(id) {
                    self.layout.move_tabs(
                        id,
                        Some(d.active),
                        DropTarget {
                            dock: Some(id),
                            zone,
                            hint: Rect::default(),
                        },
                    );
                    self.sync_current();
                }
            }
            Op::Model(k, r) => {
                let Some(chat) = self.chats.get(&k) else {
                    return;
                };
                if same_model(chat.route(), &r) {
                    return;
                }
                self.chats.get_mut(&k).unwrap().composer.selection = Some(r);
            }
            Op::Permission(k, level) => {
                if self.chats.get(&k).is_some_and(|chat| {
                    chat.session.connected
                        && chat.session.controller
                        && chat.session.permissions.is_some_and(|p| p.session != level)
                }) {
                    self.dispatch(Command::SetSessionPermission(k, level));
                }
            }
            Op::Effort(k, effort) => {
                let c = self.chats.get_mut(&k).unwrap();
                let mut route = c.route().clone();
                if let Some(m) = &mut route.model {
                    m.reasoning_effort = effort;
                    c.composer.selection = Some(route);
                }
            }
            #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
            Op::RestartUpdate(_) => unreachable!(),
            Op::Apply => unreachable!(),
        }
        if self.menu.is_none() {
            if self.menu_terminal_focus.is_some() && self.focus.is_focused(w) {
                self.restore_menu_focus(w, cx);
            }
            self.menu_terminal_focus = None;
        }
    }
    pub(crate) fn key_down(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) {
        if self.context_menu.is_some() {
            return self.context_key(e, w, cx);
        }
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if key == "escape" && !m.modified() && self.attachment_peek.dismiss() {
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.active_menu() == Some(Menu::Bot) && self.bot_picker_key(e, w, cx) {
            // Handled before the search field or generic menu dismissal.
        } else if self.active_menu() == Some(Menu::UsageStatistics) {
            if !self.statistics_key(e, w, cx) {
                return;
            }
        } else if self.active_menu() == Some(Menu::Setup) {
            if !m.modified() && !e.is_held {
                match key {
                    "escape" => self.setup_escape(w, cx),
                    "enter" => self.setup_next(w, cx),
                    _ => {}
                }
            }
        } else if self.viewer.is_some() {
            if key != "escape" || m.modified() || e.is_held {
                return;
            }
            self.close_image(w, cx);
        } else if let Some(Menu::Models(k)) = self.active_menu() {
            self.model_key(k, e, w, cx);
        } else if let Some(Menu::Effort(k)) = self.active_menu()
            && m.shift
            && !m.control
            && !m.alt
            && !m.platform
            && key.eq_ignore_ascii_case("d")
        {
            if !e.is_held {
                self.toggle_effort_default(k, w);
            }
        } else if self.active_menu() == Some(Menu::Settings) && self.shortcut_menu.is_some() {
            self.shortcut_menu_key(e);
        } else if self.active_menu() == Some(Menu::Settings) {
            if self.settings_search_key(e, w, cx) {
                return;
            }
            if !m.modified() && matches!(key, "left" | "right") && self.can_browse_setting_help(w) {
                self.browse_setting_help(key == "left", w, cx);
                cx.stop_propagation();
                w.prevent_default();
                cx.notify();
                return;
            }
            if matches!(self.menu_index, settings::TERMINAL | settings::PROMPTS)
                && key != "escape"
                && !self.focus.is_focused(w)
                && !self.can_browse_setting_help(w)
            {
                return;
            }
            if (self.menu_index == settings::GENERAL
                && self.settings_view.language.focus_handle(cx).is_focused(w))
                || (self.menu_index == settings::TERMINAL
                    && self.settings_view.shell.focus_handle(cx).is_focused(w))
                || (self.menu_index == settings::VOICE
                    && self.voice.correction_adapter.focus_handle(cx).is_focused(w))
            {
                return;
            }
            if self.menu_index == settings::VOICE
                && key != "escape"
                && self
                    .voice
                    .fields
                    .iter()
                    .any(|field| field.read(cx).focus_handle(cx).is_focused(w))
            {
                return;
            }
            if self.menu_index == settings::KEYS
                && self.key_filter.read(cx).focus_handle(cx).is_focused(w)
                && key != "escape"
                && key != "tab"
            {
                return;
            }

            if self.menu_index == settings::APPEARANCE
                && !self.focus.is_focused(w)
                && (key != "escape"
                    || !self
                        .fonts
                        .iter()
                        .any(|p| p.read(cx).focus_handle(cx).is_focused(w)))
            {
                return;
            }
            match key {
                "escape" if !e.is_held && !m.modified() => self.dismiss_menu(w, cx),
                "tab" | "up" | "down" => {
                    w.focus(&self.focus, cx);
                    self.shortcuts.capture = None;
                    let count = settings::pages().len();
                    self.select_settings_page(
                        (self.menu_index + if key == "up" || m.shift { count - 1 } else { 1 })
                            % count,
                        w,
                        cx,
                    );
                }
                "enter" if self.menu_index == settings::UPDATES && !e.is_held && !m.modified() => {
                    self.settings_update_click(w, cx);
                    cx.notify();
                }
                "enter"
                    if self.menu_index == settings::GENERAL
                        && self.paste_limit.read(cx).focus_handle(cx).is_focused(w)
                        && !e.is_held
                        && !m.modified() =>
                {
                    self.apply_paste_limit(cx);
                }
                _ => return,
            }
        } else if key == "escape" && !m.modified() && self.active_menu().is_some() {
            if !e.is_held {
                if matches!(self.active_menu(), Some(Menu::History(_))) {
                    self.history_escape(w, cx);
                } else {
                    self.dismiss_menu(w, cx);
                }
            }
        } else if let Some(menu) = self.active_menu() {
            if matches!(menu, Menu::Rename(_) | Menu::Bot | Menu::ProjectMemory) || m.modified() {
                return;
            }
            let rows = self.options(menu, cx);
            let n = rows.len();
            if n == 0 {
                return;
            }
            self.menu_index = self.menu_index.min(n - 1);
            match key {
                "up" => self.menu_index = (self.menu_index + n - 1) % n,
                "down" => self.menu_index = (self.menu_index + 1) % n,
                "enter" if !e.is_held => self.execute(rows[self.menu_index].1.clone(), w, cx),
                _ => return,
            }
            if matches!(menu, Menu::Effort(_)) && matches!(key, "up" | "down") {
                self.picker.navigate(w);
                self.picker.models_scroll.scroll_to_item(self.menu_index);
            }
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
    fn options(&self, menu: Menu, _cx: &App) -> Vec<(String, Op)> {
        let k = self.current;
        let mut rows = vec![];
        let mut add = |text: &str, op| rows.push((text.to_owned(), op));
        match menu {
            Menu::Bot
            | Menu::ProjectMemory
            | Menu::Settings
            | Menu::UsageStatistics
            | Menu::Setup
            | Menu::Models(_)
            | Menu::History(_) => {}
            Menu::Permissions(k) => {
                let label = tr("跟随默认", "Use default");
                if let Some(global) = self
                    .chats
                    .get(&k)
                    .and_then(|c| c.session.permissions)
                    .map(|p| p.global)
                {
                    add(
                        &format!("{label} · {}", permission_label(global)),
                        Op::Permission(k, None),
                    );
                } else {
                    add(label, Op::Permission(k, None));
                }
                for level in PERMISSION_LEVELS {
                    add(permission_label(level), Op::Permission(k, Some(level)));
                }
            }
            Menu::File => {
                add(tr("新建会话", "New conversation"), Op::New);
                if self.remote_workspace(k).is_none() {
                    if let Some(chat) = self.panel_target() {
                        add(
                            tr("新建会话终端", "New conversation terminal"),
                            Op::Terminal(PanelPlace::Conversation(chat)),
                        );
                    }
                    add(
                        tr("新建 Dock 终端", "New dock terminal"),
                        Op::Terminal(PanelPlace::Dock),
                    );
                }
                add(tr("添加项目文件夹…", "Add project folder…"), Op::Add);
                add(
                    tr("刷新最近会话", "Refresh recent conversations"),
                    Op::Refresh,
                );
                if k != 0 {
                    add(tr("关闭标签页", "Close tab"), Op::Close(k));
                    if self
                        .chats
                        .get(&k)
                        .and_then(|chat| chat.can_force_end())
                        .is_some()
                    {
                        add(
                            tr("强制结束会话任务…", "Force End session work…"),
                            Op::RequestForceEnd(k),
                        );
                    }
                }
            }
            Menu::Context => unreachable!(),
            Menu::Edit => {
                add(tr("搜索会话", "Search conversations"), Op::Search);
                if self.chats.contains_key(&k) {
                    if self.remote_workspace(k).is_none() {
                        add(
                            if self.bot_profile(k).is_some() {
                                tr("Bot 资料…", "Bot profile…")
                            } else {
                                tr("重命名会话…", "Rename conversation…")
                            },
                            Op::Rename(k),
                        );
                    }
                    add(tr("复制会话内容", "Copy conversation"), Op::Copy(k));
                }
            }
            Menu::View => {
                add(tr("使用统计…", "Usage statistics…"), Op::UsageStatistics);
                add(tr("项目栏", "Projects"), Op::Side);
                if self.chats.contains_key(&k) {
                    add(tr("切换预览", "Toggle preview"), Op::Preview(k));
                }
                add(tr("恢复默认布局", "Reset layout"), Op::Reset);
            }
            Menu::Help => {}
            #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
            Menu::DesktopUpdate => {
                if let Some(confirmation) = self.update_confirmation(_cx) {
                    for &choice in confirmation.choices {
                        add(choice.label(), Op::RestartUpdate(choice));
                    }
                }
            }
            Menu::WorkspaceActions(chat, start) => {
                if let Some(c) = self.chats.get(&chat).filter(|c| c.remote.is_none()) {
                    for button in self
                        .actions
                        .buttons(&c.session.info.cwd)
                        .into_iter()
                        .skip(start)
                    {
                        add(&button.label(), Op::WorkspaceAction(chat, button.id, false));
                        if let Some(key) = button.output {
                            add(
                                &format!(
                                    "{} · {}",
                                    button.action.name,
                                    tr("查看输出", "View output")
                                ),
                                Op::ActionOutput(chat, key),
                            );
                        }
                    }
                }
            }
            Menu::ConfirmAction(chat, id) => {
                add(tr("取消", "Cancel"), Op::Cancel);
                if self.action_confirmation(chat, id).is_some() {
                    add(
                        tr("运行工作区命令", "Run workspace command"),
                        Op::WorkspaceAction(chat, id, true),
                    );
                }
            }
            Menu::ConfirmTerminal(k) => {
                add(tr("取消", "Cancel"), Op::Cancel);
                add(
                    tr("终止任务并关闭终端", "Stop task and close terminal"),
                    Op::StopTerminal(k),
                );
            }
            Menu::ConfirmText(k, delivery) => {
                add(tr("取消", "Cancel"), Op::Cancel);
                add(tr("确定", "Confirm"), Op::SendText(k, delivery));
            }
            Menu::ConfirmWithdrawal(k, review) => {
                add(tr("取消", "Cancel"), Op::Cancel);
                add(tr("全部撤回", "Withdraw all"), Op::WithdrawAll(k, review));
            }
            Menu::ConfirmForceEnd(k, fence) => {
                add(tr("取消", "Cancel"), Op::Cancel);
                if self.chats.get(&k).and_then(|chat| chat.can_force_end()) == Some(fence) {
                    add(tr("强制结束", "Force End"), Op::ForceEnd(k, fence));
                }
            }
            Menu::ConfirmChatPanels(k, how) => {
                add(tr("取消", "Cancel"), Op::Cancel);
                add(
                    if how == ChatClose::Dismiss
                        && self.shortcut_row_action(k) == Some(crate::desktop::RowAction::Delete)
                    {
                        tr(
                            "终止终端任务并删除临时会话及工作区",
                            "Stop terminal tasks and delete temporary session and workspace",
                        )
                    } else {
                        tr(
                            "终止终端任务并关闭会话",
                            "Stop terminal tasks and close conversation",
                        )
                    },
                    Op::StopChatPanels(k, how),
                );
            }
            Menu::SessionPanels(k) => {
                if let Some(c) = self.chats.get(&k) {
                    add(
                        conversation::preview_title(),
                        Op::SelectPanel(k, PanelTab::Preview),
                    );
                    if c.panels.status.is_some() {
                        add(
                            conversation::status_title(),
                            Op::SelectPanel(k, PanelTab::Status),
                        );
                    }
                    for key in &c.panels.instances {
                        add(
                            self.panels[key].title(),
                            Op::SelectPanel(k, PanelTab::Instance(*key)),
                        );
                    }
                    let full = c.panels_full();
                    add(
                        if full {
                            tr("还原会话面板", "Restore conversation panels")
                        } else {
                            tr("最大化会话面板", "Maximize conversation panels")
                        },
                        Op::SizePanels(k, full),
                    );
                }
            }
            Menu::ReturnPanel(key) => {
                if self.panel_place(key) == Some(PanelPlace::Dock) {
                    for (dock_index, dock) in self.layout.docks().into_iter().enumerate() {
                        for (tab_index, &chat) in dock.tabs.iter().enumerate() {
                            if self.is_open_chat(chat) && self.remote_workspace(chat).is_none() {
                                add(
                                    &format!(
                                        "{} {}.{} · {} · {}",
                                        tr("标签", "Tab"),
                                        dock_index + 1,
                                        tab_index + 1,
                                        self.title(chat),
                                        self.chats[&chat].session.info.cwd.display()
                                    ),
                                    Op::ReturnPanel(key, chat),
                                );
                            }
                        }
                    }
                }
            }
            Menu::ConfirmDelete(_) => {
                add(tr("取消", "Cancel"), Op::Cancel);
                add(tr("永久删除历史", "Delete history permanently"), Op::Delete);
            }
            Menu::Rename(k) => {
                add(tr("保存会话标题", "Save conversation title"), Op::Apply);
                add(
                    tr("恢复自动命名", "Resume automatic naming"),
                    Op::AutoName(k),
                );
            }
            Menu::Dock(id) => {
                if let Some(d) = self.layout.dock(id) {
                    let k = d.active;
                    if self.chats.contains_key(&k) {
                        if self.remote_workspace(k).is_none() {
                            add(
                                if self.bot_profile(k).is_some() {
                                    tr("Bot 资料…", "Bot profile…")
                                } else {
                                    tr("重命名会话…", "Rename conversation…")
                                },
                                Op::Rename(k),
                            );
                        }
                        add(tr("复制会话内容", "Copy conversation"), Op::Copy(k));
                    }
                    if k != 0 {
                        add(tr("关闭标签页", "Close tab"), Op::Close(k));
                    }
                    if d.tabs.contains(&0) {
                        add(tr("已隐藏项目…", "Hidden projects…"), Op::HiddenProjects);
                    }
                    if d.tabs.len() > 1 {
                        add(tr("向右拆分", "Split right"), Op::Split(id, Zone::Right));
                        add(tr("向下拆分", "Split down"), Op::Split(id, Zone::Bottom));
                    }
                    let mut probe = self.layout.clone();
                    probe.toggle_fold(id);
                    if probe.dock(id).is_some_and(|d| d.folded.is_some()) {
                        add(tr("折叠 Dock", "Fold dock"), Op::Fold(id));
                    }
                    add(
                        if self.layout.maximized().is_some() {
                            tr("还原 Dock", "Restore dock")
                        } else {
                            tr("最大化 Dock", "Maximize dock")
                        },
                        Op::Max(id),
                    );
                    add(tr("恢复默认布局", "Reset layout"), Op::Reset);
                }
            }
            Menu::RemoteModels(k, effort) => {
                let Some(models) = self
                    .remote_workspace(k)
                    .and_then(|ws| self.remote.get(ws))
                    .and_then(|page| page.models.as_ref())
                else {
                    return rows;
                };
                for choice in &models.choices {
                    let route = &choice.route;
                    if effort {
                        if same_model(self.chats[&k].route(), route) {
                            add(
                                tr("模型默认", "Model default"),
                                Op::Effort(
                                    k,
                                    route
                                        .model
                                        .as_ref()
                                        .and_then(|m| m.reasoning_effort.clone()),
                                ),
                            );
                            for value in &choice.efforts {
                                add(value, Op::Effort(k, Some(value.clone())));
                            }
                            break;
                        }
                    } else {
                        let mut name = route.backend.display_name().to_owned();
                        if let Some(m) = &route.model {
                            name.push_str(&format!(" · {}/{}", m.provider, m.model));
                        }
                        add(&name, Op::Model(k, route.clone()));
                    }
                }
            }
            Menu::Effort(k) => {
                let Some(chat) = self.chats.get(&k) else {
                    return rows;
                };
                add(tr("模型默认", "Model default"), Op::Effort(k, None));
                let route = chat.route();
                if let Some((_, options)) = self.efforts.iter().find(|(r, _)| same_model(r, route))
                {
                    for effort in options {
                        add(effort, Op::Effort(k, Some(effort.clone())));
                    }
                }
            }
        }
        rows
    }

    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    fn update_menu(&self, p: Point<Pixels>, w: &mut Window, cx: &Cx) -> AnyElement {
        use yummy_gpui::kit::component::ActiveTheme;

        let Some(confirmation) = self.update_confirmation(cx) else {
            return div().into_any_element();
        };
        let colors = crate::theme::colors(cx);
        let theme = cx.theme();
        let opened = self.opened_menu;
        let rem = w.rem_size();
        let intro_height = rem
            * if confirmation.saved_path.is_some() {
                10.
            } else if confirmation.notice.is_some() {
                7.
            } else {
                5.
            };
        let row_height = px(32.).max((rem * (13. / 16.)).max(theme.mono_font_size) * 1.5 + px(6.));
        let gap = px(4.);
        let count = confirmation.choices.len();
        let selected = count.checked_sub(1).map(|last| self.menu_index.min(last));
        let highlights =
            crate::motion::SlidingHighlights::new("update-restart-highlights", selected, w);
        let body = column()
            .child(
                column()
                    .h(intro_height)
                    .p(px(10.))
                    .gap(px(5.))
                    .child(div().child(format!(
                        "{} · {}",
                        if confirmation.saved_path.is_some() {
                            tr("安装包已保存", "Package saved")
                        } else {
                            tr("更新已验证", "Update verified")
                        },
                        confirmation.tag,
                    )))
                    .child(
                        div()
                            .text_color(rgb(colors.text_secondary))
                            .child(confirmation.summary),
                    )
                    .children(confirmation.saved_path.map(|path| {
                        div()
                            .id("saved-update-path")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .whitespace_normal()
                            .child(path.to_owned())
                    }))
                    .children(confirmation.notice.map(|notice| {
                        div()
                            .text_color(rgb(colors.warning))
                            .child(notice.to_owned())
                    })),
            )
            .child(
                column()
                    .relative()
                    .gap(gap)
                    .child(highlights.layer(
                        theme.secondary_hover.into(),
                        theme.secondary_active.opacity(0.6).into(),
                        px(7.),
                    ))
                    .children(confirmation.choices.iter().copied().enumerate().map(
                        |(i, choice)| {
                            highlights
                                .item(i, row().id(i))
                                .role(Role::Button)
                                .aria_label(choice.label())
                                .h(row_height)
                                .px(px(10.))
                                .gap(px(10.))
                                .cursor_pointer()
                                .child(glyph(
                                    if confirmation.saved_path.is_some() {
                                        Glyph::Copy
                                    } else {
                                        Glyph::RefreshCw
                                    },
                                    15.,
                                ))
                                .child(div().truncate().child(choice.label()))
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    cx.stop_propagation();
                                    if s.opened_menu == opened
                                        && s.active_menu() == Some(Menu::DesktopUpdate)
                                    {
                                        s.execute(Op::RestartUpdate(choice), w, cx);
                                        cx.notify();
                                    }
                                }))
                        },
                    )),
            );
        let height =
            intro_height + row_height * count as f32 + gap * count.saturating_sub(1) as f32;
        options_popup("update-restart-menu", Vec::new(), opened, None)
            .at(point(p.x, p.y.max(px(self.viewport.y))))
            .header(body, size(rem * 23., height))
            .on_dismiss(cx.listener(move |s, _, w, cx| {
                if s.opened_menu == opened && s.active_menu() == Some(Menu::DesktopUpdate) {
                    s.dismiss_menu(w, cx);
                }
            }))
            .into_any_element()
    }

    pub(super) fn overlay(
        &self,
        m: Menu,
        p: Point<Pixels>,
        settings_progress: f32,
        w: &mut Window,
        cx: &mut Cx,
    ) -> AnyElement {
        let colors = crate::theme::colors(cx);
        match m {
            Menu::Bot => return self.bot_modal(w, cx).into_any_element(),
            Menu::ProjectMemory => return self.project_memory_modal(w, cx).into_any_element(),
            Menu::Setup => return self.setup_modal(w, cx).into_any_element(),
            Menu::UsageStatistics => return self.statistics_modal(w, cx).into_any_element(),
            Menu::Settings => {
                return self
                    .settings_modal(settings_progress, w, cx)
                    .into_any_element();
            }
            Menu::Models(k) => return self.model_popup(k, p, w, cx).into_any_element(),
            Menu::Effort(k) => return self.effort_popup(k, p, w, cx),
            #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
            Menu::DesktopUpdate => return self.update_menu(p, w, cx),
            _ => {}
        }
        let (rows, actions): (Vec<_>, Vec<_>) = self
            .options(m, cx)
            .into_iter()
            .map(|(label, op)| (op.row(label, self, w, cx), op))
            .unzip();
        let count = rows.len();
        let opened = self.opened_menu;
        let id = "options";
        let highlighted = count.checked_sub(1).map(|last| self.menu_index.min(last));
        let mut list = options_popup(id, rows, opened, highlighted)
            .on_select(cx.listener(move |s, i: &usize, w, cx| {
                if s.opened_menu == opened && s.active_menu() == Some(m) {
                    s.execute(actions[*i].clone(), w, cx);
                    cx.notify();
                }
            }))
            .on_dismiss(cx.listener(move |s, _, w, cx| {
                if s.opened_menu == opened && s.active_menu() == Some(m) {
                    s.dismiss_menu(w, cx);
                }
            }));
        list = match m {
            Menu::ConfirmDelete(_)
            | Menu::ConfirmAction(..)
            | Menu::ConfirmTerminal(_)
            | Menu::ConfirmChatPanels(..)
            | Menu::ConfirmText(..)
            | Menu::ConfirmWithdrawal(..)
            | Menu::ConfirmForceEnd(..) => list,
            Menu::SessionPanels(_) => list.above(p, px(18.)),
            Menu::Permissions(_) | Menu::WorkspaceActions(..) => list.above(p, px(6.)),
            _ => list.at(point(p.x, p.y.max(px(self.viewport.y)))),
        };
        if m == Menu::Help {
            let keys = self
                .shortcuts
                .active
                .entries()
                .map(|(scope, action)| {
                    (
                        crate::i18n::action_name(action),
                        self.shortcuts.active.label(scope, action),
                    )
                })
                .chain([
                    (tr("滚轮缩放", "Wheel zoom"), primary_key!("Scroll").into()),
                    (tr("命令和技能", "Commands and skills"), "/".into()),
                    (tr("项目路径", "Project paths"), "@".into()),
                    (tr("补全选中项", "Complete selection"), "Tab".into()),
                    (
                        tr("执行选中命令或补全", "Run selected command or complete"),
                        "Enter".into(),
                    ),
                    (
                        tr("关闭补全并保留输入", "Dismiss completion and keep text"),
                        "Esc".into(),
                    ),
                ]);
            let height = (w.rem_size() * 29.).min(w.viewport_size().height * 0.75);
            let help = column()
                .id("shortcut-help")
                .h(height)
                .overflow_y_scroll()
                .text_size(type_size(13.))
                .p(px(10.))
                .line_height(type_size(25.))
                .child(div().flex_none().child(tr(
                    "e Desktop\n拖动标签以排序、合并或分屏。\n拖动面板右上角的圆弧移动整组，双击标签最大化。\n单击工具更新预览，双击展开。\n单击链接打开，右键复制目标。右键文字、标签或会话显示菜单。",
                    "e Desktop\nDrag tabs to reorder, merge or split.\nDrag the corner arc to move a dock. Double-click a tab to maximize.\nClick a tool to preview, double-click to expand.\nClick a link to open it, right-click to copy its target. Right-click text, tabs or conversations for actions.",
                )))
                .children(keys.map(|(label, shortcut)| {
                    row()
                        .h(type_size(25.))
                        .flex_shrink_0()
                        .child(menu_label(label, &shortcut, w, cx))
                }));
            list = list.header(
                help,
                size(
                    (w.rem_size() * 32.).min(w.viewport_size().width * 0.9),
                    height,
                ),
            );
        }
        if matches!(m, Menu::Rename(_)) {
            list = list.header(
                text_input(
                    &self.rename,
                    tr("会话名称", "Conversation name"),
                    InputSize::default(),
                    cx,
                    |input| input.context_menu(text_context(cx, self.rename.clone())),
                ),
                size(px(250.), px(40.)),
            );
        }
        if let Menu::ConfirmAction(chat, id) = m {
            let text = self.action_confirmation(chat, id).unwrap_or_else(|| {
                tr(
                    "配置已更改，请重新选择。",
                    "Configuration changed. Select the action again.",
                )
                .into()
            });
            let bounds = size(
                (w.rem_size() * 32.).min(w.viewport_size().width * 0.86),
                (w.rem_size() * 9.).min(w.viewport_size().height * 0.5),
            );
            list = list.header(
                column()
                    .id("action-review")
                    .w(bounds.width)
                    .h(bounds.height)
                    .overflow_y_scroll()
                    .p(px(10.))
                    .text_size(type_size(13.))
                    .child(
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .whitespace_normal()
                            .child(text),
                    ),
                bounds,
            );
        } else if let Menu::ConfirmTerminal(k) = m {
            list = list.header(
                div().p(px(10.)).child(format!(
                    "{} · {}",
                    self.title(k),
                    tr("任务仍在运行", "Task still running")
                )),
                size(w.rem_size() * 23., w.rem_size() * 3.),
            );
        } else if let Menu::ConfirmChatPanels(k, _) = m {
            list = list.header(
                div().p(px(10.)).child(format!(
                    "{} · {}",
                    self.title(k),
                    tr("终端任务仍在运行", "Terminal tasks are still running")
                )),
                size(w.rem_size() * 25., w.rem_size() * 3.),
            );
        } else if let Menu::ConfirmText(..) = m {
            list = list.header(
                div().p(px(10.)).child(tr(
                    "您发送的不是一个合法命令，会作为普通文本发送",
                    "This is not a valid command. It will be sent as plain text.",
                )),
                size(w.rem_size() * 26., w.rem_size() * 4.),
            );
        } else if let Menu::ConfirmWithdrawal(_, review) = m {
            let mut agent = review.agent.display_name().to_owned();
            agent[..1].make_ascii_uppercase();
            let count = review.count;
            list = list.header(
                div().p(px(10.)).child(
                    tr(
                        "由于 {agent} 限制，这会撤回所有插入消息（{count} 条）",
                        "{agent} only supports withdrawing all steering messages ({count}).",
                    )
                    .replace("{agent}", &agent)
                    .replace("{count}", &count.to_string()),
                ),
                size(w.rem_size() * 28., w.rem_size() * 4.),
            );
        } else if let Menu::ConfirmForceEnd(k, _) = m {
            list = list.header(
                column().p(px(10.)).gap(px(8.))
                    .child(self.title(k))
                    .child(tr(
                        "停止本会话拥有的进程和任务，并清空未发送的消息。保留草稿和历史。先前的工作可能已发生，强制结束不会撤销它。",
                        "Stop this conversation's owned processes and tasks and discard unsent messages. Keep drafts and history. Force End cannot undo work that may already have happened.",
                    )),
                size(w.rem_size() * 28., w.rem_size() * 7.),
            );
        } else if matches!(m, Menu::ConfirmDelete(_)) {
            let path = self
                .menu_project
                .as_deref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let warning = column()
                .p(px(10.))
                .gap(px(8.))
                .text_size(type_size(13.))
                .line_height(type_size(22.))
                .child(div().text_size(type_size(16.)).child(tr("删除此项目的 e 历史？", "Delete e history for this project?")))
                .child(
                    div()
                        .id("delete-path")
                        .max_h(px(66.))
                        .overflow_y_scroll()
                        .text_color(rgb(colors.accent))
                        .child(path),
                )
                .child(
                    tr("将永久删除此项目的 e 会话历史、附件和快照。此操作不可撤销，不会删除项目文件。", "This permanently deletes conversation history, attachments and snapshots. Project files are not affected."),
                );
            list = list.header(warning, size(w.rem_size() * 25., w.rem_size() * 11.));
        } else if count == 0 && m != Menu::Help {
            list = list.header(
                div()
                    .p(px(10.))
                    .text_color(rgb(colors.text_secondary))
                    .child(tr("暂无可用选项", "No options available")),
                size(px(150.), px(40.)),
            );
        }
        list.into_any_element()
    }
}
