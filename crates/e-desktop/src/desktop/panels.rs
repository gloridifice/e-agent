use super::*;
use crate::settings::StatusWidth;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PanelTab {
    #[default]
    Preview,
    Status,
    Instance(Key),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelPlace {
    Conversation(Key),
    Dock,
}

pub(crate) enum MovablePanel {
    Terminal(crate::ui::TerminalTab),
}

impl MovablePanel {
    pub(crate) fn title(&self) -> &str {
        match self {
            Self::Terminal(tab) => &tab.title,
        }
    }

    pub(crate) fn body(&self) -> Div {
        match self {
            Self::Terminal(tab) => tab.body(),
        }
    }

    pub(crate) fn focus(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Terminal(tab) => tab.focus(cx),
        }
    }

    pub(super) fn busy(&self, cx: &App) -> bool {
        match self {
            Self::Terminal(tab) => tab.busy(cx),
        }
    }

    pub(super) fn cwd(&self) -> &std::path::Path {
        match self {
            Self::Terminal(tab) => &tab.cwd,
        }
    }

    pub(crate) fn as_terminal(&self) -> Option<&crate::ui::TerminalTab> {
        match self {
            Self::Terminal(tab) => Some(tab),
        }
    }
}

pub(crate) struct PanelArea {
    pub(crate) status: Option<Box<BotStatus>>,
    pub(crate) instances: Vec<Key>,
    pub(crate) active: PanelTab,
    recent: Vec<PanelTab>,
    pub(crate) tabs: ScrollHandle,
    pub(crate) show_empty: bool,
    pub(crate) auto_hidden: bool,
    pub(crate) last_width: f32,
    pub(crate) full: bool,
}

#[derive(Default)]
pub(crate) struct BotStatus {
    pub(crate) sessions_folded: bool,
    pub(crate) attachments_open: bool,
    pub(crate) scroll: ScrollHandle,
    pub(crate) files: crate::content::links::documents::StatusFiles,
    pub(crate) dispatches: Vec<usize>,
}

impl Default for PanelArea {
    fn default() -> Self {
        Self {
            status: None,
            instances: Vec::new(),
            active: PanelTab::Preview,
            recent: Vec::new(),
            tabs: ScrollHandle::new(),
            show_empty: false,
            auto_hidden: true,
            last_width: 0.,
            full: false,
        }
    }
}

impl PanelArea {
    pub(super) fn set_bot(&mut self, bot: bool, prefs: &mut Preview) {
        if bot == self.status.is_some() {
            return;
        }
        self.last_width = 0.;
        if bot {
            self.status = Some(Box::default());
            // Old layouts saved every Bot with its empty tool preview hidden.
            if prefs.status_width.is_none() {
                prefs.hidden = false;
                prefs.status_width = Some(StatusWidth::Auto);
            }
            if self.active == PanelTab::Preview {
                self.select(PanelTab::Status);
            }
        } else {
            self.status = None;
            self.recent.retain(|tab| *tab != PanelTab::Status);
            if self.active == PanelTab::Status {
                self.select(PanelTab::Preview);
            }
        }
    }

    pub(crate) fn preferred_width(&self, prefs: Preview, dock: f32) -> f32 {
        if self.active != PanelTab::Status {
            return dock * prefs.fraction;
        }
        match prefs.status_width.unwrap_or_default() {
            StatusWidth::Auto => (dock * 0.3).clamp(260., 352.),
            StatusWidth::Fraction(f) => dock * f,
        }
    }

    pub(crate) fn select(&mut self, tab: PanelTab) -> bool {
        let index = match tab {
            PanelTab::Preview => 0,
            PanelTab::Status if self.status.is_some() => 1,
            PanelTab::Status => return false,
            PanelTab::Instance(key) => {
                let Some(i) = self.instances.iter().position(|k| *k == key) else {
                    return false;
                };
                i + 1 + usize::from(self.status.is_some())
            }
        };
        self.active = tab;
        self.recent.retain(|t| *t != tab);
        self.recent.push(tab);
        self.tabs.scroll_to_item(index);
        true
    }

    fn insert(&mut self, key: Key) {
        debug_assert!(!self.instances.contains(&key));
        self.instances.push(key);
        self.select(PanelTab::Instance(key));
    }

    fn remove(&mut self, key: Key) {
        let tab = PanelTab::Instance(key);
        let Some(i) = self.instances.iter().position(|k| *k == key) else {
            return;
        };
        self.instances.remove(i);
        self.recent.retain(|t| *t != tab);
        if self.active == tab {
            self.select(self.recent.last().copied().unwrap_or_default());
        } else if let PanelTab::Instance(active) = self.active
            && let Some(i) = self.instances.iter().position(|k| *k == active)
        {
            self.tabs
                .scroll_to_item(i + 1 + usize::from(self.status.is_some()));
        }
    }

    pub(crate) fn resize(&mut self, width: f32) {
        if self.last_width != width {
            if self.status.is_some() {
                self.auto_hidden = width < crate::ui::CHAT_MIN + crate::ui::PREVIEW_MIN;
            } else if width >= 900. {
                self.auto_hidden = false;
            } else if width <= 800. {
                self.auto_hidden = true;
            }
            self.last_width = width;
        }
    }
}

impl Desktop {
    pub(crate) fn is_open_chat(&self, key: Key) -> bool {
        !self.deleting_temporary.contains(&key)
            && self.chats.get(&key).is_some_and(|chat| {
                chat.session.settled.is_none() && chat.composer.editor.is_some()
            })
            && self.layout.docks().iter().any(|d| d.tabs.contains(&key))
    }

    pub(crate) fn panel_target(&self) -> Option<Key> {
        if self.remote_workspace(self.current).is_some() {
            return None;
        }
        self.layout
            .dock(self.layout.focused())
            .map(|dock| dock.active)
            .into_iter()
            .chain(self.recent_chats.iter().rev().copied())
            .chain(
                self.layout
                    .docks()
                    .into_iter()
                    .flat_map(|d| d.tabs.iter().copied()),
            )
            .find(|&key| self.is_open_chat(key) && self.remote_workspace(key).is_none())
    }

    pub(crate) fn panel_place(&self, key: Key) -> Option<PanelPlace> {
        self.panels.get(&key)?;
        if self.layout.docks().iter().any(|d| d.tabs.contains(&key)) {
            return Some(PanelPlace::Dock);
        }
        self.chats.iter().find_map(|(&chat, state)| {
            state
                .panels
                .instances
                .contains(&key)
                .then_some(PanelPlace::Conversation(chat))
        })
    }

    pub(crate) fn new_terminal(
        &mut self,
        place: PanelPlace,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.loaded {
            self.local_error(tr("工作区尚未就绪", "Workspace not ready"));
            return;
        }
        if self
            .remote_workspace(match place {
                PanelPlace::Conversation(key) => key,
                PanelPlace::Dock => self.current,
            })
            .is_some()
        {
            return;
        }
        let cwd = match place {
            PanelPlace::Conversation(key) => {
                if !self.is_open_chat(key) {
                    return;
                }
                self.chats[&key].session.info.cwd.clone()
            }
            PanelPlace::Dock => self
                .focused_terminal(w, cx)
                .or(self.menu_terminal_focus)
                .and_then(|key| self.panels.get(&key))
                .map_or_else(|| self.cwd(), |panel| panel.cwd().to_owned()),
        };
        if self.deleting_temporary.iter().any(|key| {
            self.chats
                .get(key)
                .is_some_and(|chat| cwd.starts_with(&chat.session.info.cwd))
        }) {
            self.local_error(tr(
                "正在删除临时工作区",
                "Temporary workspace deletion in progress",
            ));
            return;
        }
        let key = self.alloc();
        self.terminal_count += 1;
        let (tab, exit) = crate::ui::TerminalTab::new(
            self.shell.config(cx),
            cwd,
            self.demo.then(|| self.default_dir.clone()),
            self.terminal_count,
            w,
            cx,
        );
        self.panels.insert(key, MovablePanel::Terminal(tab));
        self.place_panel(key, place, w, cx);
        cx.spawn_in(w, async move |desktop, cx| {
            if exit.recv().await.is_ok() {
                let _ = desktop.update_in(cx, |s, w, cx| s.shell_exited(key, w, cx));
            }
        })
        .detach();
    }

    pub(super) fn place_panel(
        &mut self,
        key: Key,
        place: PanelPlace,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match place {
            PanelPlace::Dock => {
                // The new tab is not in the tree yet; only existing dock tabs are candidates.
                self.layout.open_terminal(key, self.viewport, |k| {
                    self.panels
                        .get(&k)
                        .and_then(MovablePanel::as_terminal)
                        .is_some()
                });
                self.tab_motion.open(key);
                self.activate(key, None, w, cx);
            }
            PanelPlace::Conversation(chat) => {
                self.chats.get_mut(&chat).unwrap().panels.insert(key);
                self.layout.open(chat, None);
                self.measure_focused_panels(chat);
                self.chats.get_mut(&chat).unwrap().reveal_panels();
                self.activate(chat, None, w, cx);
            }
        }
    }

    pub(super) fn measure_focused_panels(&mut self, chat: Key) {
        if let Some(c) = self.chats.get_mut(&chat)
            && let Some(width) = self
                .layout
                .geometry(self.viewport)
                .docks
                .into_iter()
                .find_map(|(id, rect)| (id == self.layout.focused()).then_some(rect.w))
        {
            c.panels.resize(width);
        }
    }

    pub(crate) fn move_panel(
        &mut self,
        key: Key,
        to: PanelPlace,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.panel_place(key) else {
            return;
        };
        if from == to
            || matches!(to, PanelPlace::Conversation(chat) if !self.is_open_chat(chat) || self.remote_workspace(chat).is_some())
        {
            return;
        }
        self.unplace_panel(key, from);
        self.place_panel(key, to, w, cx);
    }

    fn unplace_panel(&mut self, key: Key, place: PanelPlace) {
        match place {
            PanelPlace::Dock => self.remove_tab(key),
            PanelPlace::Conversation(chat) => self.chats.get_mut(&chat).unwrap().panels.remove(key),
        }
    }

    fn shell_exited(&mut self, key: Key, w: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.panel_place(key) else {
            return;
        };
        let owns_menu = matches!(self.menu,
            Some((Menu::ConfirmTerminal(k) | Menu::ReturnPanel(k), _)) if k == key);
        if owns_menu {
            self.menu = None;
        }
        let restore = self.panels[&key].focus(cx).is_focused(w)
            || (owns_menu && self.menu_terminal_focus == Some(key));
        self.remove_panel(key, place, restore, w, cx);
        if self.menu_terminal_focus == Some(key) {
            self.menu_terminal_focus = self.menu.as_ref().and_then(|_| self.active_terminal());
        }
    }

    pub(crate) fn close_panel(&mut self, key: Key, w: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.panel_place(key) else {
            return;
        };
        let restore_focus =
            self.panels[&key].focus(cx).is_focused(w) || self.menu_terminal_focus == Some(key);
        let dock_active = place == PanelPlace::Dock
            && self
                .layout
                .dock(self.layout.focused())
                .is_some_and(|d| d.active == key);
        let inner_active = matches!(place, PanelPlace::Conversation(chat)
            if self.layout.dock(self.layout.focused()).is_some_and(|d| d.active == chat)
                && self.chats[&chat].panels.active == PanelTab::Instance(key));
        self.remove_panel(
            key,
            place,
            restore_focus || dock_active || inner_active,
            w,
            cx,
        );
    }

    fn remove_panel(
        &mut self,
        key: Key,
        place: PanelPlace,
        restore_focus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unplace_panel(key, place);
        self.panels.remove(&key);
        if restore_focus {
            self.focus_active_surface(w, cx);
        }
        cx.notify();
    }

    pub(super) fn release_chat_panels(&mut self, chat: Key) {
        if let Some(chat) = self.chats.get_mut(&chat) {
            for key in std::mem::take(&mut chat.panels).instances {
                self.panels.remove(&key);
            }
        }
        self.recent_chats.retain(|k| *k != chat);
    }

    pub(super) fn busy_chat_panels(&self, chat: Key, cx: &App) -> bool {
        self.chats.get(&chat).is_some_and(|chat| {
            chat.panels
                .instances
                .iter()
                .any(|key| self.panels[key].busy(cx))
        })
    }

    pub(crate) fn select_panel(
        &mut self,
        chat: Key,
        tab: PanelTab,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_open_chat(chat) {
            return;
        }
        let c = self.chats.get_mut(&chat).unwrap();
        if c.panels.select(tab) {
            c.reveal_panels();
            self.preview_focus = (tab == PanelTab::Preview).then_some(chat);
            match tab {
                PanelTab::Preview | PanelTab::Status => w.focus(&self.focus, cx),
                PanelTab::Instance(key) => w.focus(&self.panels[&key].focus(cx), cx),
            }
        }
    }

    pub(crate) fn select_tool(
        &mut self,
        chat: Key,
        token: usize,
        reveal: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(c) = self.chats.get_mut(&chat)
            && let Some(index) = c.transcript.index.resolve(token)
            && (c.remote.is_none() || crate::content::previewable(&c.transcript.items[index]))
        {
            c.panels.select(PanelTab::Preview);
            c.select(index, reveal);
            c.preview.manual_preview = true;
            if reveal {
                self.preview_focus = Some(chat);
                w.focus(&self.focus, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn toggle_panel_area(&mut self, chat: Key, w: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.chats.get_mut(&chat) else {
            return;
        };
        c.toggle();
        if c.panels_collapsed() {
            self.preview_focus = None;
            if self.terminal_focus_handle(w, cx).is_some() {
                self.focus_active_surface(w, cx);
            }
        } else if let PanelTab::Instance(key) = c.panels.active {
            w.focus(&self.panels[&key].focus(cx), cx);
        }
    }

    pub(crate) fn active_terminal(&self) -> Option<Key> {
        let key = self.layout.dock(self.layout.focused())?.active;
        if self.panels.contains_key(&key) {
            return Some(key);
        }
        let c = self.chats.get(&key)?;
        if let PanelTab::Instance(key) = c.panels.active
            && (c.panels.full || !c.panels_collapsed())
        {
            return Some(key);
        }
        None
    }

    fn terminal_focus_handle(&self, w: &Window, cx: &App) -> Option<Key> {
        self.panels
            .iter()
            .find_map(|(&key, panel)| panel.focus(cx).is_focused(w).then_some(key))
    }

    pub(crate) fn focused_terminal(&self, w: &Window, cx: &App) -> Option<Key> {
        self.active_terminal()
            .filter(|key| self.panels[key].focus(cx).is_focused(w))
    }

    pub(crate) fn repair_terminal_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.terminal_focus_handle(w, cx)
            && self.active_terminal() != Some(key)
        {
            self.focus_active_surface(w, cx);
        }
    }

    pub(crate) fn focus_active_surface(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.active_terminal() {
            w.focus(&self.panels[&key].focus(cx), cx);
        } else if let Some(key) = self
            .layout
            .dock(self.layout.focused())
            .map(|dock| dock.active)
            && let Some(c) = self.chats.get(&key)
            && !c.panels_full()
            && let Some(editor) = c.input_editor()
        {
            cx.focus_view(editor, w);
        } else {
            w.focus(&self.focus, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PanelArea, PanelTab, Preview, StatusWidth};

    #[test]
    fn workspace_bot_migrates_hidden_preview_once_and_restores_status_after_terminal() {
        let mut prefs = Preview {
            hidden: true,
            ..Default::default()
        };
        let mut area = PanelArea::default();
        assert!(!area.select(PanelTab::Status));
        area.set_bot(true, &mut prefs);
        area.resize(740.);
        assert!(!prefs.hidden && !area.auto_hidden);
        assert_eq!(area.active, PanelTab::Status);
        assert_eq!(area.preferred_width(prefs, 740.), 260.);
        assert_eq!(area.preferred_width(prefs, 1800.), 352.);
        assert_eq!(prefs.fraction, 0.4);
        area.insert(3);
        area.remove(3);
        assert_eq!(area.active, PanelTab::Status);
        area.select(PanelTab::Preview);
        area.set_bot(true, &mut prefs);
        assert_eq!(area.active, PanelTab::Preview);

        prefs.hidden = true;
        prefs.status_width = Some(StatusWidth::Fraction(0.36));
        let mut restored = PanelArea::default();
        restored.set_bot(true, &mut prefs);
        assert!(prefs.hidden);
        assert_eq!(restored.preferred_width(prefs, 1000.), 360.);
        restored.resize(490.);
        assert!(restored.auto_hidden);
        restored.resize(740.);
        assert!(!restored.auto_hidden);
        restored.set_bot(false, &mut prefs);
        assert_eq!(restored.active, PanelTab::Preview);
        assert!(!restored.select(PanelTab::Status));
    }
}
