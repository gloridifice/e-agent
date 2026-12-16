use std::collections::HashSet;

use e_runtime::agent::{CatalogEvent, ModelDescriptor, ModelProvider, ModelSelection};
use serde_json::Value;

use super::{identity, PROVIDER};

pub(super) const MAX_MODELS: usize = 1024;

pub(super) struct Catalog {
    pub option: String,
    pub current: String,
    models: Vec<ModelDescriptor>,
}

impl Catalog {
    pub fn parse(response: &Value) -> Option<Self> {
        let choices = response.get("configOptions")?.as_array()?;
        let mut options = choices.iter().filter(|v| v["category"] == "model");
        let model = options.next()?;
        if options.next().is_some() || model["type"] != "select" {
            return None;
        }
        let option = model["id"].as_str().filter(|s| identity(s))?;
        let current = model["currentValue"].as_str().filter(|s| identity(s))?;
        let entries = model["options"].as_array()?;
        let mut ids = HashSet::new();
        let mut models = Vec::new();
        for entry in entries.iter().take(MAX_MODELS + 1) {
            if let Some(group) = entry["options"].as_array() {
                for choice in group {
                    models.push(model_descriptor(choice, &mut ids)?);
                }
            } else {
                models.push(model_descriptor(entry, &mut ids)?);
            }
        }
        if entries.len() > MAX_MODELS || !ids.contains(current) {
            return None;
        }
        Some(Self {
            option: option.into(),
            current: current.into(),
            models,
        })
    }

    pub fn contains(&self, id: &str) -> bool {
        self.models.iter().any(|model| model.id == id)
    }

    pub fn selection(&self) -> ModelSelection {
        ModelSelection {
            provider: PROVIDER.into(),
            model: self.current.clone(),
            reasoning_effort: None,
        }
    }

    pub fn event(catalog: Option<&Self>) -> CatalogEvent {
        CatalogEvent::Models {
            providers: catalog
                .map(|catalog| {
                    vec![ModelProvider {
                        id: PROVIDER.into(),
                        name: "Cursor".into(),
                        models: catalog.models.clone(),
                    }]
                })
                .unwrap_or_default(),
            current: catalog.map(Self::selection),
        }
    }
}

fn model_descriptor<'a>(choice: &'a Value, ids: &mut HashSet<&'a str>) -> Option<ModelDescriptor> {
    let id = choice["value"].as_str().filter(|s| identity(s))?;
    if ids.len() == MAX_MODELS || !ids.insert(id) {
        return None;
    }
    let name = choice["name"]
        .as_str()
        .filter(|name| {
            !name.trim().is_empty() && name.len() <= 256 && name.chars().all(|c| !c.is_control())
        })
        .unwrap_or(id);
    Some(ModelDescriptor {
        id: id.into(),
        name: name.into(),
        description: None,
        context_window: None,
        reasoning: None,
    })
}
