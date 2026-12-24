use std::collections::{HashMap, HashSet};

use e_runtime::agent::{
    CatalogEvent, ModelDescriptor, ModelProvider, ModelReasoning, ModelSelection, ReasoningEffort,
};
use serde_json::Value;

pub(super) const MAX_MODELS: usize = 1024;
pub(super) const MODEL: &str = "model";
pub(super) const EFFORT: &str = "reasoning_effort";

pub(super) struct Catalog {
    pub current: ModelSelection,
    pub(super) providers: Vec<ModelProvider>,
    values: HashMap<(String, String), String>,
    efforts: HashSet<String>,
}

pub(super) fn identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub(super) fn label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn option<'a>(options: &'a [Value], id: &str, category: &str) -> Option<Option<&'a Value>> {
    let mut found = options
        .iter()
        .filter(|option| option["id"] == id || option["category"] == category);
    let Some(option) = found.next() else {
        return Some(None);
    };
    (found.next().is_none()
        && option["id"] == id
        && option["category"] == category
        && option["type"] == "select")
        .then_some(Some(option))
}

fn route(wire: &str) -> Option<(String, String)> {
    // The qualified DSH ACP server encodes the route as a JSON pair. Keep
    // the original string too: ACP select values are opaque to the client.
    if wire.len() > 2048 {
        return None;
    }
    let [provider, model] = serde_json::from_str::<[String; 2]>(wire).ok()?;
    (identity(&provider) && identity(&model)).then_some((provider, model))
}

impl Catalog {
    pub fn parse(response: &Value) -> Option<Option<Self>> {
        let Some(options) = response.get("configOptions") else {
            return Some(None);
        };
        let options = options.as_array()?;
        let model = option(options, MODEL, MODEL)?;
        let effort = option(options, EFFORT, "thought_level")?;
        let Some(model) = model else {
            return if effort.is_none() { Some(None) } else { None };
        };
        let current_wire = model["currentValue"].as_str()?;
        let (provider, model_id) = route(current_wire)?;
        let (reasoning, reasoning_effort, efforts) = match effort {
            None => (None, None, HashSet::new()),
            Some(effort) => {
                let current = effort["currentValue"].as_str()?;
                let options = effort["options"].as_array()?;
                let mut seen = HashSet::new();
                let mut choices = Vec::new();
                if options.len() > 64 {
                    return None;
                }
                for entry in options {
                    let id = entry["value"].as_str()?;
                    if (!id.is_empty() && !identity(id)) || !seen.insert(id.to_owned()) {
                        return None;
                    }
                    if !id.is_empty() {
                        choices.push(ReasoningEffort {
                            id: id.into(),
                            name: entry["name"]
                                .as_str()
                                .filter(|s| label(s))
                                .unwrap_or(id)
                                .into(),
                            description: None,
                        });
                    }
                }
                if !seen.contains(current) {
                    return None;
                }
                (
                    Some(ModelReasoning {
                        efforts: choices,
                        default_effort: None,
                    }),
                    (!current.is_empty()).then(|| current.to_owned()),
                    seen,
                )
            }
        };
        let mut values = HashMap::new();
        let mut groups = HashSet::new();
        let mut providers = Vec::new();
        for group in model["options"].as_array()? {
            let id = group["group"].as_str().filter(|s| identity(s))?;
            let options = group["options"].as_array()?;
            if options.is_empty() || !groups.insert(id) || values.len() + options.len() > MAX_MODELS
            {
                return None;
            }
            let mut models = Vec::new();
            for entry in options {
                let value = entry["value"].as_str()?;
                let key = route(value)?;
                if key.0 != id || values.insert(key.clone(), value.to_owned()).is_some() {
                    return None;
                }
                let model = key.1;
                models.push(ModelDescriptor {
                    name: entry["name"]
                        .as_str()
                        .filter(|s| label(s))
                        .unwrap_or(&model)
                        .into(),
                    id: model,
                    description: None,
                    context_window: None,
                    reasoning: (value == current_wire).then(|| reasoning.clone()).flatten(),
                });
            }
            providers.push(ModelProvider {
                id: id.into(),
                name: group["name"]
                    .as_str()
                    .filter(|s| label(s))
                    .unwrap_or(id)
                    .into(),
                models,
            });
        }
        if values.get(&(provider.clone(), model_id.clone()))?.as_str() != current_wire {
            return None;
        }
        Some(Some(Self {
            current: ModelSelection {
                provider,
                model: model_id,
                reasoning_effort,
            },
            providers,
            values,
            efforts,
        }))
    }

    pub fn value(&self, target: &ModelSelection) -> Option<&str> {
        self.values
            .get(&(target.provider.clone(), target.model.clone()))
            .map(String::as_str)
    }

    pub fn supports_effort(&self, value: &str) -> bool {
        self.efforts.contains(value)
    }

    pub fn event(&self) -> CatalogEvent {
        CatalogEvent::Models {
            providers: self.providers.clone(),
            current: Some(self.current.clone()),
        }
    }
}
