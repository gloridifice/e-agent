use super::*;
use crate::theme::{self, Preset};
use e_runtime::{AgentRegistry, BackendId};

#[cfg(test)]
mod tests;

pub(crate) struct Setup {
    pub first: bool,
    pub step: usize,
    pub original_language: Language,
    pub original_theme: Preset,
    pub compact: bool,
    pub alert_mode: alerts::Mode,
    pub memory: Option<bool>,
    initial_memory: Option<bool>,
    pub agents: AgentRegistry,
    pub installed: Option<Vec<BackendId>>,
    pub scanning: Option<Instant>,
    pub error: Option<String>,
    baseline: AgentRegistry,
    defaults: Option<AgentRegistry>,
    pending: Option<tempfile::TempPath>,
    pub retry_publish: bool,
}

impl Setup {
    pub fn saving(&self) -> bool {
        self.pending.is_some()
    }

    pub fn ready(&self) -> bool {
        self.defaults.is_some()
    }

    pub fn seed_memory(&mut self, enabled: bool) {
        if self.initial_memory.is_none() {
            self.initial_memory = Some(enabled);
            self.memory = Some(enabled);
        }
    }

    fn scanned(&mut self, installed: Option<Vec<BackendId>>, configured: Option<AgentRegistry>) {
        if self.defaults.is_none() {
            let seed = self.first && configured.is_none();
            self.baseline = configured.unwrap_or_default();
            self.agents = self.baseline.clone();
            if seed && let Some(ids) = &installed {
                for id in BackendId::ALL
                    .into_iter()
                    .filter(|id| id.available_for_selection())
                {
                    self.agents.set(id, ids.contains(&id));
                }
            }
            self.defaults = Some(self.agents.clone());
        }
        self.installed = installed;
        self.scanning = None;
    }
}

fn system_language() -> Language {
    let locale = sys_locale::get_locale().unwrap_or_default();
    match locale
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "zh" => Language::Chinese,
        "fr" => Language::French,
        "ja" => Language::Japanese,
        "de" => Language::German,
        "es" => Language::Spanish,
        "ko" => Language::Korean,
        _ => Language::English,
    }
}

impl Desktop {
    pub(crate) fn open_setup(&mut self, first: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.setup = Some(Setup {
            first,
            step: 0,
            original_language: self.language,
            original_theme: theme::selected(cx),
            compact: self.compact_tool_calls,
            alert_mode: self.alerts.preferences.mode,
            memory: None,
            initial_memory: None,
            agents: AgentRegistry::default(),
            installed: None,
            scanning: None,
            error: None,
            baseline: AgentRegistry::default(),
            defaults: None,
            pending: None,
            retry_publish: false,
        });
        if first {
            self.preview_language(system_language(), w, cx);
        }
        self.popup(Menu::Setup, w, cx);
        self.scan_setup();
        self.memory_preference(e_runtime::project_memory::Preference::Read);
    }

    pub(crate) fn scan_setup(&mut self) {
        let Some(setup) = &mut self.setup else { return };
        if setup.scanning.is_some() || setup.saving() {
            return;
        }
        let token = Instant::now();
        setup.scanning = Some(token);
        setup.error = None;
        if !self.dispatch(Command::ScanAgents(token)) {
            self.setup_scan(token, None, None);
        }
    }

    pub(super) fn setup_scan(
        &mut self,
        token: Instant,
        installed: Option<Vec<BackendId>>,
        mut configured: Option<AgentRegistry>,
    ) {
        let Some(setup) = &mut self.setup else { return };
        if setup.scanning != Some(token) {
            return;
        }
        if configured.is_none() && (!setup.first || installed.is_none()) {
            let mut active = AgentRegistry::default();
            for id in BackendId::ALL
                .into_iter()
                .filter(|id| id.available_for_selection())
            {
                active.set(id, self.models.iter().any(|r| r.backend == id));
            }
            configured = Some(active);
        }
        setup.scanned(installed, configured);
    }

    pub(crate) fn setup_escape(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.setup else { return };
        if setup.saving() {
            return;
        }
        if !setup.first {
            self.leave_setup(w, cx);
        } else {
            setup.step = setup.step.saturating_sub(1);
        }
    }

    pub(crate) fn setup_next(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.setup else { return };
        if setup.retry_publish {
            let memory = setup.memory.unwrap_or(false);
            self.setup_saved(Ok(memory), w, cx);
        } else if !setup.saving() {
            if setup.step < 4 {
                if (setup.step != 1 || setup.ready()) && (setup.step != 3 || setup.memory.is_some())
                {
                    setup.step += 1;
                }
            } else {
                self.save_setup(cx);
            }
        }
    }

    pub(crate) fn leave_setup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.setup else { return };
        if setup.saving() {
            return;
        }
        if setup.first {
            let Some(defaults) = setup.defaults.clone() else {
                return;
            };
            let Some(memory) = setup.initial_memory else {
                return;
            };
            setup.agents = defaults;
            setup.memory = Some(memory);
            setup.compact = true;
            setup.alert_mode = alerts::Mode::Off;
            self.preview_language(system_language(), w, cx);
            theme::apply(Preset::Ferra, cx);
            self.save_setup(cx);
        } else {
            let setup = self.setup.take().unwrap();
            self.preview_language(setup.original_language, w, cx);
            theme::apply(setup.original_theme, cx);
            self.menu = None;
            self.popup(Menu::Settings, w, cx);
        }
    }

    fn save_setup(&mut self, cx: &App) {
        let setup = self.setup.as_ref().unwrap();
        let Some(memory) = setup.memory else {
            return;
        };
        if !self.loaded || !setup.ready() {
            return;
        }
        let mut saved = self.snapshot(cx);
        saved.theme = theme::selected(cx);
        saved.language = self.language;
        saved.compact_tool_calls = setup.compact;
        saved.alerts.mode = setup.alert_mode;
        let changes = BackendId::ALL
            .into_iter()
            .filter_map(|id| {
                let enabled = setup.agents.contains(id);
                (enabled != setup.baseline.contains(id)).then_some((id, enabled))
            })
            .collect();
        let staged = saved.stage(&self.settings_path);
        let setup = self.setup.as_mut().unwrap();
        match staged {
            Ok(file) => {
                setup.error = None;
                setup.pending = Some(file);
                if !self.dispatch(Command::ApplySetup(changes, memory)) {
                    self.setup.as_mut().unwrap().pending = None;
                }
            }
            Err(e) => setup.error = Some(e.to_string()),
        }
    }

    pub(super) fn setup_saved(
        &mut self,
        result: Result<bool, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(setup) = &mut self.setup else { return };
        let Some(pending) = setup.pending.take() else {
            return;
        };
        match result {
            Ok(enabled) => self.project_memory.value = Some(enabled),
            Err(error) => {
                setup.error = Some(error);
                return;
            }
        }
        if let Err(error) = pending.persist(&self.settings_path) {
            setup.error = Some(error.error.to_string());
            setup.retry_publish = true;
            setup.pending = Some(error.path);
            return;
        }
        let setup = self.setup.take().unwrap();
        self.menu = None;
        if self.alerts.preferences.mode != setup.alert_mode {
            self.alerts.configure(setup.alert_mode);
        }
        self.set_compact_tool_calls(setup.compact, w);
        if setup.first && !self.models.is_empty() {
            self.create(self.default_dir.clone(), None, w, cx);
        } else {
            w.focus(&self.focus, cx);
        }
    }
}
