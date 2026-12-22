use std::collections::{HashMap, HashSet};

use e_runtime::agent::{
    CatalogEvent, ModelDescriptor, ModelProvider, ModelReasoning, ModelSelection, ReasoningEffort,
};
use serde_json::Value;

use super::{identity, PROVIDER};

const MAX_MODELS: usize = 1024;
const MAX_EFFORTS: usize = 32;

pub(super) struct Catalog {
    pub option: String,
    pub current: String,
    pub effort: Option<Effort>,
    models: Vec<ModelDescriptor>,
}

pub(super) struct Effort {
    pub option: String,
    pub current: String,
    choices: Vec<ReasoningEffort>,
}

impl Effort {
    pub fn contains(&self, value: &str) -> bool {
        self.choices.iter().any(|choice| choice.id == value)
    }
}

impl Catalog {
    pub fn parse(response: &Value) -> Option<Self> {
        let options = response["configOptions"].as_array()?;
        let model = Select::find(options, "model", MAX_MODELS)?;
        let effort = Select::find(options, "thought_level", MAX_EFFORTS).map(|select| Effort {
            option: select.id.into(),
            current: select.current.into(),
            choices: select.efforts(),
        });
        let models = model.choices.into_iter().map(Choice::model).collect();
        Some(Self {
            option: model.id.into(),
            current: model.current.into(),
            effort,
            models,
        })
    }

    pub fn contains(&self, id: &str) -> bool {
        self.models.iter().any(|model| model.id == id)
    }

    pub fn current_effort(&self) -> Option<&str> {
        self.effort.as_ref().map(|effort| effort.current.as_str())
    }

    pub fn selection(&self) -> ModelSelection {
        ModelSelection {
            provider: PROVIDER.into(),
            model: self.current.clone(),
            reasoning_effort: self.current_effort().map(str::to_owned),
        }
    }

    pub fn event(&self, metadata: Option<&ModelProvider>) -> CatalogEvent {
        let reasoning: HashMap<_, _> = metadata
            .into_iter()
            .flat_map(|provider| &provider.models)
            .filter_map(|model| Some((model.id.as_str(), model.reasoning.as_ref()?)))
            .collect();
        let mut models = self.models.clone();
        for model in &mut models {
            let metadata = reasoning.get(model.id.as_str());
            model.reasoning = if model.id == self.current {
                self.effort.as_ref().map(|live| ModelReasoning {
                    efforts: live.choices.clone(),
                    default_effort: metadata
                        .and_then(|info| info.default_effort.as_ref())
                        .filter(|value| live.contains(value))
                        .cloned(),
                })
            } else {
                metadata.map(|info| (*info).clone())
            };
        }
        CatalogEvent::Models {
            providers: vec![provider(models)],
            current: Some(self.selection()),
        }
    }
}

pub(super) fn metadata(response: &Value) -> Option<ModelProvider> {
    let rows = response["models"].as_array()?;
    if rows.is_empty() || rows.len() > MAX_MODELS {
        return None;
    }
    let mut seen = HashSet::new();
    let mut models = Vec::with_capacity(rows.len());
    for row in rows {
        let choice = Choice::parse(row)?;
        if !seen.insert(choice.id) {
            return None;
        }
        let mut model = choice.model();
        model.reasoning = Select::find(
            row["configOptions"].as_array()?,
            "thought_level",
            MAX_EFFORTS,
        )
        .map(|select| ModelReasoning {
            efforts: select.efforts(),
            default_effort: Some(select.current.into()),
        });
        models.push(model);
    }
    Some(provider(models))
}

fn provider(models: Vec<ModelDescriptor>) -> ModelProvider {
    ModelProvider {
        id: PROVIDER.into(),
        name: "Cursor".into(),
        models,
    }
}

struct Select<'a> {
    id: &'a str,
    current: &'a str,
    choices: Vec<Choice<'a>>,
}

impl<'a> Select<'a> {
    fn find(options: &'a [Value], category: &str, limit: usize) -> Option<Self> {
        let mut matches = options
            .iter()
            .filter(|option| option["category"] == category);
        let option = matches.next()?;
        if matches.next().is_some() || option["type"] != "select" {
            return None;
        }
        let id = option["id"].as_str().filter(|s| identity(s))?;
        if options.iter().filter(|option| option["id"] == id).count() != 1 {
            return None;
        }
        let current = option["currentValue"].as_str().filter(|s| identity(s))?;
        let entries = option["options"].as_array()?;
        if entries.len() > limit {
            return None;
        }
        let mut ids = HashSet::new();
        let mut choices = Vec::new();
        for entry in entries {
            let values = match entry["options"].as_array() {
                Some(group) => group.as_slice(),
                None => std::slice::from_ref(entry),
            };
            for value in values {
                let choice = Choice::parse(value)?;
                if choices.len() == limit || !ids.insert(choice.id) {
                    return None;
                }
                choices.push(choice);
            }
        }
        ids.contains(current).then_some(Self {
            id,
            current,
            choices,
        })
    }

    fn efforts(&self) -> Vec<ReasoningEffort> {
        self.choices
            .iter()
            .map(|choice| ReasoningEffort {
                id: choice.id.into(),
                name: choice.name.into(),
                description: None,
            })
            .collect()
    }
}

struct Choice<'a> {
    id: &'a str,
    name: &'a str,
}

impl<'a> Choice<'a> {
    fn parse(value: &'a Value) -> Option<Self> {
        let id = value["value"].as_str().filter(|s| identity(s))?;
        let name = value["name"]
            .as_str()
            .filter(|name| {
                !name.trim().is_empty()
                    && name.len() <= 256
                    && name.chars().all(|c| !c.is_control())
            })
            .unwrap_or(id);
        Some(Self { id, name })
    }

    fn model(self) -> ModelDescriptor {
        ModelDescriptor {
            id: self.id.into(),
            name: self.name.into(),
            description: None,
            context_window: None,
            reasoning: None,
        }
    }
}
