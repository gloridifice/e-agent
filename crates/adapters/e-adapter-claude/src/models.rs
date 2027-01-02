use e_runtime::{
    agent::{ModelDescriptor, ModelProvider, ModelReasoning, ModelSelection, ReasoningEffort},
    RuntimeError,
};
use serde_json::{json, Value};
use std::collections::HashMap;

use super::{
    has_sdk_catalog, invalid, route_error,
    transport::{control, text, Transport},
    valid_id, PROVIDER,
};

type Result<T> = std::result::Result<T, RuntimeError>;

const MAX_MODELS: usize = 128;
const EFFORTS: &[(&str, &str)] = &[
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("xhigh", "Extra high"),
    ("max", "Max"),
];

pub(super) fn valid_effort(effort: &str) -> bool {
    EFFORTS.iter().any(|(id, _)| *id == effort)
}

struct Entry {
    model: ModelDescriptor,
    selector: String,
}

#[derive(Default)]
pub(super) struct Catalog(Vec<Entry>);

impl Catalog {
    pub(super) fn read(init: &Value, version: &str) -> Result<Self> {
        let rows = init["models"].as_array().ok_or_else(invalid)?;
        if !has_sdk_catalog(version) {
            return Ok(Self::default());
        }
        if text(init, "claude_code_version") != Some(version)
            || text(init, "session_state") != Some("idle")
            || rows.len() > MAX_MODELS
        {
            return Err(invalid());
        }
        let mut models: Vec<Entry> = Vec::new();
        let mut indices = HashMap::new();
        for row in rows {
            let Some(value) = text(row, "value").filter(|value| valid_id(value)) else {
                return Err(invalid());
            };
            if value == "default" {
                continue;
            }
            // SDK labels (including custom role names) are not route IDs.
            let Some(id) = text(row, "resolvedModel").filter(|id| *id != "default" && valid_id(id))
            else {
                continue;
            };
            let reasoning = advertised_efforts(row);
            if let Some(&index) = indices.get(id) {
                let entry: &mut Entry = &mut models[index];
                let model = &mut entry.model;
                model.reasoning = intersect(model.reasoning.take(), reasoning);
                continue;
            }
            indices.insert(id, models.len());
            models.push(Entry {
                model: ModelDescriptor {
                    id: id.into(),
                    name: label(row, "displayName", 256).unwrap_or_else(|| id.into()),
                    description: label(row, "description", 512),
                    context_window: None,
                    reasoning,
                },
                selector: value.into(),
            });
        }
        Ok(Self(models))
    }

    pub(super) fn providers(&self, current: &str) -> Vec<ModelProvider> {
        let mut models: Vec<_> = self.0.iter().map(|entry| entry.model.clone()).collect();
        if !models.iter().any(|model| model.id == current) {
            models.push(ModelDescriptor {
                id: current.into(),
                name: current.into(),
                description: None,
                context_window: None,
                reasoning: None,
            });
        }
        vec![ModelProvider {
            id: PROVIDER.into(),
            name: "Claude Code".into(),
            models,
        }]
    }

    fn entry(&self, model: &str) -> Option<&Entry> {
        self.0.iter().find(|entry| entry.model.id == model)
    }

    pub(super) async fn select(
        &self,
        pipe: &mut Transport,
        session: &str,
        version: &str,
        current: &ModelSelection,
        requested: &ModelSelection,
    ) -> Result<ModelSelection> {
        if !self.accepts(requested) {
            return Err(route_error());
        }
        if current.model != requested.model {
            let selector = self.selector(&requested.model);
            let set =
                super::transport::set_model(pipe, session, selector, &requested.model).await?;
            if has_sdk_catalog(version) && text(&set, "model") != Some(&requested.model) {
                return Err(route_error());
            }
        }
        self.confirm(pipe, session, version, Some(requested)).await
    }

    pub(super) fn selector<'a>(&'a self, requested: &'a str) -> &'a str {
        self.entry(requested)
            .map_or(requested, |entry| &entry.selector)
    }

    fn supports_effort(&self, model: &str, effort: &str) -> bool {
        self.entry(model)
            .and_then(|entry| entry.model.reasoning.as_ref())
            .is_some_and(|reasoning| reasoning.efforts.iter().any(|level| level.id == effort))
    }

    pub(super) fn accepts(&self, route: &ModelSelection) -> bool {
        route
            .reasoning_effort
            .as_deref()
            .is_none_or(|effort| self.supports_effort(&route.model, effort))
    }

    pub(super) async fn confirm(
        &self,
        pipe: &mut Transport,
        session: &str,
        version: &str,
        selected: Option<&ModelSelection>,
    ) -> Result<ModelSelection> {
        if selected.is_some_and(|route| !self.accepts(route)) {
            return Err(route_error());
        }
        let requested_effort = selected.and_then(|route| route.reasoning_effort.as_deref());
        let observation = if has_sdk_catalog(version) {
            if let Some(effort) = requested_effort {
                control(
                    pipe,
                    session,
                    json!({"subtype":"apply_flag_settings", "settings":{"effortLevel":effort}}),
                )
                .await?;
            }
            // Reading context usage on a populated session can make token-count API calls.
            control(pipe, session, json!({"subtype":"get_settings"})).await?
        } else {
            control(pipe, session, json!({"subtype":"get_context_usage"})).await?
        };
        self.read_selection(version, &observation, selected)
    }

    pub(super) fn read_selection(
        &self,
        version: &str,
        observation: &Value,
        selected: Option<&ModelSelection>,
    ) -> Result<ModelSelection> {
        if has_sdk_catalog(version) {
            self.read_settings(observation, selected)
        } else {
            self.selection(model_id(observation)?, None, selected)
        }
    }

    pub(super) fn read_settings(
        &self,
        observation: &Value,
        selected: Option<&ModelSelection>,
    ) -> Result<ModelSelection> {
        let applied = &observation["applied"];
        self.selection(model_id(applied)?, text(applied, "effort"), selected)
    }

    fn selection(
        &self,
        model: String,
        effort: Option<&str>,
        selected: Option<&ModelSelection>,
    ) -> Result<ModelSelection> {
        let reasoning_effort = effort.filter(|effort| self.supports_effort(&model, effort));
        if selected.is_some_and(|route| route.model != model)
            || selected
                .and_then(|route| route.reasoning_effort.as_deref())
                .is_some_and(|requested| Some(requested) != reasoning_effort)
        {
            return Err(route_error());
        }
        Ok(ModelSelection {
            provider: PROVIDER.into(),
            model,
            reasoning_effort: reasoning_effort.map(str::to_owned),
        })
    }
}

fn label(row: &Value, field: &str, max: usize) -> Option<String> {
    text(row, field)
        .filter(|label| {
            !label.trim().is_empty() && label.len() <= max && !label.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

fn advertised_efforts(row: &Value) -> Option<ModelReasoning> {
    if row["supportsEffort"].as_bool() != Some(true) {
        return None;
    }
    let advertised = row["supportedEffortLevels"].as_array()?;
    let efforts: Vec<_> = EFFORTS
        .iter()
        .filter(|(id, _)| advertised.iter().any(|level| level.as_str() == Some(id)))
        .map(|(id, name)| ReasoningEffort {
            id: (*id).into(),
            name: (*name).into(),
            description: None,
        })
        .collect();
    (!efforts.is_empty()).then_some(ModelReasoning {
        efforts,
        default_effort: None,
    })
}

fn intersect(
    left: Option<ModelReasoning>,
    right: Option<ModelReasoning>,
) -> Option<ModelReasoning> {
    let (mut left, right) = (left?, right?);
    left.efforts
        .retain(|effort| right.efforts.iter().any(|other| other.id == effort.id));
    (!left.efforts.is_empty()).then_some(left)
}

fn model_id(observation: &Value) -> Result<String> {
    text(observation, "model")
        .filter(|id| valid_id(id))
        .map(str::to_owned)
        .ok_or_else(route_error)
}
