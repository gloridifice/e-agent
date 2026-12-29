use super::*;
use crate::ui::TerminalTab;
use std::{path::Path, sync::Arc};

mod config;
use config::Config;
pub(crate) use config::{Action, Animation, Kind as ActionKind};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Starting,
    Running,
    Stopping,
}

#[derive(Clone)]
pub(crate) struct Button {
    pub id: Key,
    pub action: Arc<Action>,
    pub phase: Phase,
    pub output: Option<Key>,
}

impl Button {
    pub fn can_stop(&self) -> bool {
        self.phase == Phase::Running && self.action.kind == ActionKind::Process
    }
}

struct Definition {
    id: Key,
    action: Arc<Action>,
    approved: bool,
}

struct Output {
    key: Key,
    tab: TerminalTab,
    action: Arc<Action>,
    phase: Phase,
}

#[derive(Default)]
struct Workspace {
    definitions: Vec<Definition>,
    outputs: BTreeMap<String, Output>,
    watch: Option<Task<()>>,
    errors: Vec<String>,
}

impl Workspace {
    fn replace(&mut self, config: Config, mut allocate: impl FnMut() -> Key) {
        let previous: HashMap<_, _> = self
            .definitions
            .iter()
            .map(|d| (&d.action.name, d))
            .collect();
        self.definitions = config
            .actions
            .into_iter()
            .map(|action| {
                let approved = previous
                    .get(&action.name)
                    .is_some_and(|old| old.approved && old.action.same_execution(&action));
                Definition {
                    id: allocate(),
                    action,
                    approved,
                }
            })
            .collect();
        self.outputs.retain(|name, output| {
            output.phase != Phase::Idle || self.definitions.iter().any(|d| d.action.name == *name)
        });
        self.errors = config.errors;
    }

    fn busy(&self) -> bool {
        self.outputs.values().any(|o| o.phase != Phase::Idle)
    }

    fn buttons(&self) -> Vec<Button> {
        let live = |out: &Output| Button {
            id: out.key,
            action: out.action.clone(),
            phase: out.phase,
            output: Some(out.key),
        };
        let mut buttons: Vec<_> = self
            .definitions
            .iter()
            .map(|d| {
                let output = self.outputs.get(&d.action.name);
                if let Some(out) = output.filter(|o| o.phase != Phase::Idle) {
                    return live(out);
                }
                Button {
                    id: d.id,
                    action: d.action.clone(),
                    phase: Phase::Idle,
                    output: output.map(|o| o.key),
                }
            })
            .collect();
        for (name, out) in &self.outputs {
            if out.phase != Phase::Idle && !self.definitions.iter().any(|d| d.action.name == *name)
            {
                buttons.push(live(out));
            }
        }
        buttons
    }

    fn idle(&self, id: Key) -> Option<&Definition> {
        self.definitions.iter().find(|d| {
            d.id == id
                && self
                    .outputs
                    .get(&d.action.name)
                    .is_none_or(|o| o.phase == Phase::Idle)
        })
    }
}

#[derive(Default)]
pub(crate) struct WorkspaceActions(HashMap<PathBuf, Workspace>);

impl WorkspaceActions {
    pub fn buttons(&self, cwd: &Path) -> Vec<Button> {
        self.0.get(cwd).map(Workspace::buttons).unwrap_or_default()
    }

    pub fn busy(&self) -> bool {
        self.0.values().any(Workspace::busy)
    }

    pub(super) fn busy_under(&self, dir: &Path) -> bool {
        self.0
            .iter()
            .any(|(root, ws)| root.starts_with(dir) && ws.busy())
    }
}

impl Desktop {
    fn action_root(&self, chat: Key) -> Option<&Path> {
        let c = self.chats.get(&chat)?;
        (self.loaded
            && c.remote.is_none()
            && c.session.info.cwd.is_absolute()
            && !self.deleting_temporary.contains(&chat))
        .then_some(c.session.info.cwd.as_path())
    }

    pub(crate) fn watch_actions(&mut self, cx: &mut Context<Self>) {
        let mut visible = HashSet::new();
        for dock in self.layout.docks() {
            if let Some(root) = self.action_root(dock.active) {
                visible.insert(root.to_owned());
            }
        }
        self.actions.0.retain(|root, ws| {
            if visible.contains(root) {
                return true;
            }
            ws.watch = None;
            ws.busy()
                || self.chats.values().any(|c| {
                    c.remote.is_none() && c.composer.editor.is_some() && c.session.info.cwd == *root
                })
        });
        for root in visible {
            let ws = self.actions.0.entry(root.clone()).or_default();
            if ws.watch.is_some() {
                continue;
            }
            ws.watch = Some(cx.spawn(async move |view, cx| {
                let mut previous = None;
                loop {
                    let dir = root.clone();
                    let (last, change) = cx
                        .background_executor()
                        .spawn(async move {
                            let change = Config::load(&dir, &mut previous);
                            (previous, change)
                        })
                        .await;
                    previous = last;
                    if let Some(config) = change
                        && view
                            .update(cx, |s, cx| s.refresh_actions(&root, config, cx))
                            .is_err()
                    {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(750))
                        .await;
                }
            }));
        }
    }

    fn refresh_actions(&mut self, root: &Path, config: Config, cx: &mut Context<Self>) {
        let Some(ws) = self.actions.0.get_mut(root) else {
            return;
        };
        if config.errors == ws.errors
            && config
                .actions
                .iter()
                .eq(ws.definitions.iter().map(|d| &d.action))
        {
            return;
        }
        let warning = (config.errors != ws.errors && !config.errors.is_empty())
            .then(|| format!("{}: {}", config::FILE, config.errors.join("\n")));
        ws.replace(config, || {
            let key = self.next;
            self.next += 1;
            key
        });
        if let Some(message) = warning {
            self.report(Notification::new(
                Source::Local,
                Kind::Transient,
                Level::Warning,
                None,
                message,
            ));
        }
        cx.notify();
    }

    pub(crate) fn action_confirmation(&self, chat: Key, id: Key) -> Option<String> {
        let root = self.action_root(chat)?;
        let action = &self.actions.0.get(root)?.idle(id)?.action;
        let shell = if cfg!(windows) {
            "PowerShell"
        } else {
            "$SHELL -c"
        };
        let mut text = format!(
            "{} · {shell}\n{}\n",
            action.name,
            root.join(&action.cwd).display()
        );
        for (key, value) in &action.env {
            text.push_str(&format!("{key}={value:?}\n"));
        }
        text.push_str(&action.command);
        Some(text)
    }

    pub(crate) fn invoke_action(
        &mut self,
        chat: Key,
        id: Key,
        confirmed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_open_chat(chat) {
            return;
        }
        let Some(root) = self.action_root(chat).map(Path::to_owned) else {
            return;
        };
        let Some(ws) = self.actions.0.get_mut(&root) else {
            return;
        };
        if let Some(out) = ws.outputs.values_mut().find(|o| o.key == id) {
            if !confirmed && out.phase == Phase::Running && out.action.kind == ActionKind::Process {
                out.phase = Phase::Stopping;
                out.tab.release_process(cx);
            }
            return;
        }
        let Some(definition) = ws.idle(id) else {
            return;
        };
        if !confirmed && !definition.approved {
            self.popup(Menu::ConfirmAction(chat, id), w, cx);
            return;
        }
        let action = definition.action.clone();
        let key = self.alloc();
        let next_id = self.alloc();
        let ws = self.actions.0.get_mut(&root).unwrap();
        let definition = ws.definitions.iter_mut().find(|d| d.id == id).unwrap();
        definition.approved = true;
        definition.id = next_id;
        let (tab, events) = TerminalTab::action(action.clone(), root.join(&action.cwd), w, cx);
        let name = action.name.clone();
        let old = ws.outputs.insert(
            name.clone(),
            Output {
                key,
                tab: tab.clone(),
                action,
                phase: Phase::Starting,
            },
        );
        if let Some(old) = old
            && let Some(place) = self.panel_place(old.key)
        {
            self.close_panel(old.key, w, cx);
            self.panels.insert(key, MovablePanel::Terminal(tab));
            self.place_panel(key, place, w, cx);
        }
        cx.spawn(async move |view, cx| {
            let result =
                match events.started.recv().await {
                    Ok(Ok(())) => {
                        let _ = view.update(cx, |s, cx| {
                            if let Some(out) = s
                                .actions
                                .0
                                .get_mut(&root)
                                .and_then(|ws| ws.outputs.get_mut(&name))
                                .filter(|o| o.key == key)
                            {
                                out.phase = Phase::Running;
                                cx.notify();
                            }
                        });
                        events.exit.recv().await.map_err(|_| {
                            tr("无法读取退出状态", "Exit status unavailable").to_string()
                        })
                    }
                    Ok(Err(message)) => Err(message),
                    Err(_) => return,
                };
            let _ = view.update(cx, |s, cx| {
                let Some(ws) = s.actions.0.get_mut(&root) else {
                    return;
                };
                let Some(out) = ws.outputs.get_mut(&name).filter(|o| o.key == key) else {
                    return;
                };
                let stopped = out.phase == Phase::Stopping;
                out.phase = Phase::Idle;
                out.tab.release_process(cx);
                if !ws.definitions.iter().any(|d| d.action.name == name) {
                    ws.outputs.remove(&name);
                }
                let (level, status) = match result {
                    Err(message) => (Level::Error, message),
                    Ok(_) if stopped => (Level::Info, tr("已停止", "Stopped").into()),
                    Ok(code) if code.success() => {
                        (Level::Success, tr("已完成", "Completed").into())
                    }
                    Ok(code) => (
                        Level::Error,
                        format!("{}: {code}", tr("执行失败", "Failed")),
                    ),
                };
                s.report(Notification::new(
                    Source::Local,
                    Kind::Transient,
                    level,
                    None,
                    format!("{name} · {status}"),
                ));
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn show_action_output(
        &mut self,
        chat: Key,
        key: Key,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_open_chat(chat) {
            return;
        }
        let Some(tab) = self
            .action_root(chat)
            .and_then(|dir| self.actions.0.get(dir))
            .and_then(|ws| ws.outputs.values().find(|o| o.key == key))
            .map(|o| o.tab.clone())
        else {
            return;
        };
        let place = PanelPlace::Conversation(chat);
        match self.panel_place(key) {
            None => {
                self.panels.insert(key, MovablePanel::Terminal(tab));
                self.place_panel(key, place, w, cx);
            }
            Some(PanelPlace::Dock) => self.activate(key, None, w, cx),
            Some(from) if from == place => self.select_panel(chat, PanelTab::Instance(key), w, cx),
            Some(_) => self.move_panel(key, place, w, cx),
        }
    }
}
