use std::collections::HashMap;

use e_runtime::BackendId;

use super::*;
use crate::model_picker::{ModelDiscovery, ModelRouteIntent, ModelRouteTarget};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Column {
    Agent,
    Provider,
    Model,
}

pub struct ModelPicker {
    pub(crate) backends: Vec<BackendId>,
    discovery: HashMap<BackendId, ModelDiscovery>,
    live_backend: Option<BackendId>,
    live_providers: Vec<ModelProvider>,
    list_rows: usize,
    initial_focus_pending: bool,
    pub(crate) current_backend: BackendId,
    pub(crate) current_target: Option<ModelRouteTarget>,
    pub(crate) backend: BackendId,
    pub(crate) column: Column,
    pub(crate) providers: Vec<ModelProvider>,
    pub(crate) provider: Option<String>,
    pub(crate) model: Option<String>,
}

impl ModelPicker {
    pub(crate) fn new(
        agents: &e_runtime::AgentRegistry,
        discovery: HashMap<BackendId, ModelDiscovery>,
        current_backend: BackendId,
        current_target: Option<ModelRouteTarget>,
        live_backend: Option<BackendId>,
        live_providers: Vec<ModelProvider>,
    ) -> Self {
        let backends: Vec<_> = agents.iter().collect();
        let backend = if agents.contains(current_backend) {
            current_backend
        } else {
            backends.first().copied().unwrap_or(current_backend)
        };
        let (provider, model) = match &current_target {
            Some(ModelRouteTarget::Exact(route)) if agents.contains(current_backend) => {
                (Some(route.provider.clone()), Some(route.model.clone()))
            }
            _ => (None, None),
        };
        let mut page = Self {
            discovery,
            live_backend,
            live_providers,
            list_rows: backends.len().max(1),
            backends,
            initial_focus_pending: provider.is_some(),
            current_backend,
            current_target,
            backend,
            column: Column::Agent,
            providers: Vec::new(),
            provider,
            model,
        };
        page.refresh();
        for backend in agents.iter() {
            let providers = page.providers_for(backend);
            let mut rows = providers
                .iter()
                .filter(|provider| !provider.models.is_empty())
                .count();
            for provider in &providers {
                let default_row = usize::from(matches!(
                    backend,
                    BackendId::Claude | BackendId::Cursor | BackendId::Dsh
                ));
                rows = rows.max(provider.models.len() + default_row);
            }
            page.list_rows = page.list_rows.max(rows);
        }
        page
    }

    pub(crate) fn list_rows(&self) -> usize {
        self.list_rows
    }

    pub(crate) fn status(&self, backend: BackendId) -> &ModelDiscovery {
        static LIVE: ModelDiscovery = ModelDiscovery::Available {
            providers: Vec::new(),
            note: None,
        };
        let status = self
            .discovery
            .get(&backend)
            .unwrap_or(&ModelDiscovery::Checking);
        if self.live_backend == Some(backend)
            && !self.live_providers.is_empty()
            && !matches!(status, ModelDiscovery::Available { .. })
        {
            &LIVE
        } else {
            status
        }
    }

    fn providers_for(&self, backend: BackendId) -> Vec<ModelProvider> {
        if !self.backends.contains(&backend) {
            return Vec::new();
        }
        let mut providers = self.status(backend).providers().to_vec();
        if self.live_backend == Some(backend) {
            for live in &self.live_providers {
                if let Some(provider) = providers.iter_mut().find(|item| item.id == live.id) {
                    provider.name.clone_from(&live.name);
                    for live_model in &live.models {
                        if let Some(model) =
                            provider.models.iter_mut().find(|m| m.id == live_model.id)
                        {
                            let default = model
                                .reasoning
                                .as_ref()
                                .and_then(|reasoning| reasoning.default_effort.clone());
                            *model = live_model.clone();
                            if let Some(reasoning) = &mut model.reasoning {
                                if reasoning.default_effort.is_none() {
                                    reasoning.default_effort = default.filter(|id| {
                                        reasoning.efforts.iter().any(|level| level.id == *id)
                                    });
                                }
                            }
                        } else {
                            provider.models.push(live_model.clone());
                        }
                    }
                } else {
                    providers.push(live.clone());
                }
            }
        }
        providers.retain(|provider| !provider.models.is_empty());
        providers
    }

    pub(crate) fn publish(&mut self, backend: BackendId, status: ModelDiscovery) {
        self.discovery.insert(backend, status);
        if self.backend == backend {
            self.refresh();
        }
    }

    pub(crate) fn publish_live(
        &mut self,
        backend: BackendId,
        providers: Vec<ModelProvider>,
        current: Option<ModelSelection>,
        follow_live_target: bool,
    ) {
        let previous = self.live_backend.replace(backend);
        self.live_providers = providers;
        if follow_live_target && backend == self.current_backend {
            self.current_target = current.map(ModelRouteTarget::Exact);
        }
        if self.backend == backend || previous == Some(self.backend) {
            self.refresh();
        }
    }

    fn refresh(&mut self) {
        self.providers = self.providers_for(self.backend);
        match &self.current_target {
            Some(ModelRouteTarget::Exact(route))
                if self.initial_focus_pending
                    && self.backend == self.current_backend
                    && self.providers.iter().any(|provider| {
                        provider.id == route.provider
                            && provider.models.iter().any(|model| model.id == route.model)
                    }) =>
            {
                self.provider = Some(route.provider.clone());
                self.model = Some(route.model.clone());
                self.column = Column::Model;
                self.initial_focus_pending = false;
                return;
            }
            _ => {}
        }
        let previous = self.model.clone();
        if !self
            .providers
            .iter()
            .any(|p| Some(&p.id) == self.provider.as_ref())
        {
            if self.provider.is_some() || (self.column == Column::Model && !self.backend_default())
            {
                self.column = Column::Agent;
            }
            self.provider = self.providers.first().map(|p| p.id.clone());
            self.model = None;
        }
        if !self
            .models()
            .iter()
            .any(|m| Some(&m.id) == self.model.as_ref())
        {
            if previous.is_some() && self.column == Column::Model {
                self.column = Column::Agent;
            }
            self.model = if self.has_backend_default() {
                None
            } else {
                self.models().first().map(|m| m.id.clone())
            };
        }
        if self.column == Column::Provider && !self.show_providers() {
            self.column = Column::Agent;
        }
    }

    pub(crate) fn show_providers(&self) -> bool {
        self.providers.len() > 1
    }

    pub(crate) fn models(&self) -> &[crate::agent::ModelDescriptor] {
        self.providers
            .iter()
            .find(|p| Some(&p.id) == self.provider.as_ref())
            .map(|p| p.models.as_slice())
            .unwrap_or_default()
    }

    pub(crate) fn selected_model(&self) -> Option<&crate::agent::ModelDescriptor> {
        self.models()
            .iter()
            .find(|m| Some(&m.id) == self.model.as_ref())
    }

    pub(crate) fn has_backend_default(&self) -> bool {
        !self.backends.is_empty()
            && (matches!(
                self.backend,
                BackendId::Claude | BackendId::Cursor | BackendId::Dsh
            ) || (self.providers.is_empty()
                && matches!(self.status(self.backend), ModelDiscovery::Available { .. })))
    }

    pub(crate) fn backend_default(&self) -> bool {
        self.model.is_none() && self.has_backend_default()
    }

    fn move_column(&mut self, right: bool) {
        self.initial_focus_pending = false;
        self.column = match (self.column, right) {
            (Column::Agent, true) if self.show_providers() => Column::Provider,
            (Column::Agent | Column::Provider, true)
                if self.model.is_some() || self.backend_default() =>
            {
                Column::Model
            }
            (Column::Model, false) if self.show_providers() => Column::Provider,
            (Column::Model | Column::Provider, false) => Column::Agent,
            (column, _) => column,
        };
    }

    fn move_row(&mut self, down: bool) {
        self.initial_focus_pending = false;
        match self.column {
            Column::Agent => {
                let Some(index) = self
                    .backends
                    .iter()
                    .position(|backend| *backend == self.backend)
                else {
                    return;
                };
                let backend = self.backends[step(index, self.backends.len(), down)];
                if self.backend != backend {
                    self.backend = backend;
                    (self.provider, self.model) = match &self.current_target {
                        Some(ModelRouteTarget::Exact(route)) if backend == self.current_backend => {
                            (Some(route.provider.clone()), Some(route.model.clone()))
                        }
                        _ => (None, None),
                    };
                    self.refresh();
                }
            }
            Column::Provider => {
                if let Some(index) = self
                    .providers
                    .iter()
                    .position(|p| Some(&p.id) == self.provider.as_ref())
                {
                    let next = &self.providers[step(index, self.providers.len(), down)];
                    self.provider = Some(next.id.clone());
                    self.model = next.models.first().map(|m| m.id.clone());
                }
            }
            Column::Model => {
                let offset = usize::from(self.has_backend_default());
                let models = self.models();
                let position = models
                    .iter()
                    .position(|m| Some(&m.id) == self.model.as_ref());
                if position.is_some() || offset != 0 {
                    let index = position.map_or(0, |i| i + offset);
                    self.model = step(index, models.len() + offset, down)
                        .checked_sub(offset)
                        .and_then(|i| models.get(i))
                        .map(|m| m.id.clone());
                }
            }
        }
    }

    pub(super) fn handle_input(&mut self, key: MappedKey, config: &mut Config) -> PageOutcome {
        match key {
            Command(Action::Close) => return PageOutcome::close(),
            Command(Action::Back) => return PageOutcome::close(),
            Command(Action::Confirm) => return self.confirm(config),
            Command(Action::ToggleStartupModel) if self.column == Column::Model => {
                if let (Some(provider), Some(model)) = (&self.provider, self.selected_model()) {
                    let preference = crate::config::StartupModelPreference {
                        agent: self.backend.name().into(),
                        provider: provider.clone(),
                        model: model.id.clone(),
                    };
                    config.startup_model = if config.startup_model == preference {
                        Default::default()
                    } else {
                        preference
                    };
                    return PageOutcome {
                        close: false,
                        effects: vec![PageEffect::ConfigChanged],
                    };
                }
            }
            MappedKey::MarkModel(letter) if self.column == Column::Model => {
                if let (Some(provider), Some(model)) = (&self.provider, self.selected_model()) {
                    config.toggle_route_mark(letter, self.backend, provider, &model.id);
                    return PageOutcome {
                        close: false,
                        effects: vec![PageEffect::ConfigChanged],
                    };
                }
            }
            MappedKey::SelectModel(letter) => return self.select_mark(letter, config),
            _ => match direction_from_input(key) {
                Some(Direction::Up) => self.move_row(false),
                Some(Direction::Down) => self.move_row(true),
                Some(Direction::Left) => self.move_column(false),
                Some(Direction::Right) => self.move_column(true),
                _ => {}
            },
        }
        PageOutcome::default()
    }

    fn confirm(&mut self, config: &Config) -> PageOutcome {
        if self.column != Column::Model {
            self.move_column(true);
            return PageOutcome::default();
        }
        if self.backend_default() {
            return select_route(self.backend, ModelRouteTarget::BackendDefault);
        }
        let (Some(provider), Some(model)) = (&self.provider, self.selected_model()) else {
            return PageOutcome::default();
        };
        self.choose_model(config, self.backend, provider, model)
    }

    fn select_mark(&self, letter: char, config: &Config) -> PageOutcome {
        if let Some((backend, mark)) = config.marked_route(letter) {
            for provider in self
                .providers_for(backend)
                .into_iter()
                .filter(|p| p.id == mark.provider)
            {
                if let Some(model) = provider.models.iter().find(|m| m.id == mark.model) {
                    return self.choose_model(config, backend, &provider.id, model);
                }
            }
        }
        PageOutcome::default()
    }

    fn choose_model(
        &self,
        config: &Config,
        backend: BackendId,
        provider: &str,
        model: &crate::agent::ModelDescriptor,
    ) -> PageOutcome {
        if backend == self.current_backend
            && matches!(&self.current_target, Some(ModelRouteTarget::Exact(route))
                if route.provider == provider && route.model == model.id)
        {
            return PageOutcome::close();
        }
        select_model(
            backend,
            provider,
            &model.id,
            config.model_selection_effort(backend, provider, model),
        )
    }
}

fn step(index: usize, len: usize, down: bool) -> usize {
    if down {
        (index + 1).min(len.saturating_sub(1))
    } else {
        index.saturating_sub(1)
    }
}

fn select_model(
    backend: BackendId,
    provider: &str,
    model: &str,
    effort: Option<String>,
) -> PageOutcome {
    select_route(
        backend,
        ModelRouteTarget::Exact(ModelSelection {
            provider: provider.to_owned(),
            model: model.to_owned(),
            reasoning_effort: effort,
        }),
    )
}

fn select_route(backend: BackendId, target: ModelRouteTarget) -> PageOutcome {
    PageOutcome {
        close: true,
        effects: vec![PageEffect::SelectModelRoute(ModelRouteIntent {
            backend,
            target,
        })],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_picker_selects_claude_without_a_model_directory() {
        let backend = BackendId::from_name("claude").unwrap();
        let mut agents = e_runtime::AgentRegistry::default();
        agents.set(BackendId::Pi, false);
        let mut picker = ModelPicker::new(
            &agents,
            HashMap::from([(
                backend,
                ModelDiscovery::Available {
                    providers: Vec::new(),
                    note: None,
                },
            )]),
            BackendId::Pi,
            None,
            None,
            Vec::new(),
        );
        for _ in 0..BackendId::ALL.len() {
            assert_ne!(picker.backend, BackendId::Pi);
            if picker.backend == backend {
                break;
            }
            picker.move_row(true);
        }
        let mut config = Config::default();
        assert!(
            !picker
                .handle_input(Command(Action::Confirm), &mut config)
                .close
        );
        let outcome = picker.handle_input(Command(Action::Confirm), &mut config);
        assert!(outcome.close);
        assert!(matches!(
            outcome.effects.as_slice(),
            [PageEffect::SelectModelRoute(ModelRouteIntent {
                backend: BackendId::Claude,
                target: ModelRouteTarget::BackendDefault,
            })]
        ));
    }
}
