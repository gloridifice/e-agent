use std::collections::{HashMap, HashSet};

use e_runtime::agent::{
    CatalogEvent, ModelDescriptor, ModelProvider, ModelReasoning, ModelSelection, ReasoningEffort,
};
use serde_json::Value;

pub(super) const MAX_MODELS: usize = 1024;
pub(super) const MODEL: &str = "model";
pub(super) const EFFORT: &str = "thinking";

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
    let (provider, model) = wire.split_once('/')?;
    (identity(provider) && identity(model)).then(|| (provider.to_owned(), model.to_owned()))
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
        let mut providers: Vec<ModelProvider> = Vec::new();
        for entry in model["options"].as_array()? {
            let value = entry["value"].as_str()?;
            let key = route(value)?;
            if values.len() >= MAX_MODELS || values.insert(key.clone(), value.to_owned()).is_some()
            {
                return None;
            }
            let (id, model) = key;
            let index = providers
                .iter()
                .position(|p| p.id == id)
                .unwrap_or_else(|| {
                    providers.push(ModelProvider {
                        id: id.clone(),
                        name: id,
                        models: Vec::new(),
                    });
                    providers.len() - 1
                });
            providers[index].models.push(ModelDescriptor {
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

#[test]
fn flat_model_wire_ids_and_effort_must_be_unambiguous() {
    use serde_json::json;
    let mut response = json!({"configOptions":[
        {"id":"model","category":"model","type":"select","currentValue":"local/vendor/model","options":[{"value":"local/vendor/model"},{"value":"other/model"}]},
        {"id":"thinking","category":"thought_level","type":"select","currentValue":"off","options":[{"value":"off"}]}
    ]});
    let catalog = Catalog::parse(&response).unwrap().unwrap();
    assert_eq!(catalog.current.model, "vendor/model");
    assert_eq!(catalog.value(&catalog.current), Some("local/vendor/model"));
    assert_eq!(catalog.current.reasoning_effort.as_deref(), Some("off"));
    assert!(catalog.providers[1].models[0].reasoning.is_none());
    response["configOptions"][1]["currentValue"] = json!("high");
    assert!(Catalog::parse(&response).is_none());
    response["configOptions"][1]["currentValue"] = json!("off");
    response["configOptions"][0]["options"][1]["value"] = json!("local/vendor/model");
    assert!(Catalog::parse(&response).is_none());
}
