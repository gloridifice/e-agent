use std::collections::HashSet;

use e_runtime::{
    agent::{
        CatalogEvent, ModelDescriptor, ModelProvider, ModelReasoning, ModelSelection,
        ReasoningEffort,
    },
    RuntimeError, RuntimeErrorKind,
};
use serde_json::{json, Value};

use super::{
    error,
    wire::{bounded, valid_id},
};

pub(crate) const PROVIDER: &str = "antigravity";
const MAX_OPTIONS: usize = 256;

pub(crate) fn from_tsv(bytes: &[u8]) -> Result<Vec<ModelProvider>, RuntimeError> {
    let malformed = || {
        error(
            RuntimeErrorKind::Transport,
            "agy models returned an invalid model directory",
        )
    };
    let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let (id, label) = line.split_once('\t').ok_or_else(malformed)?;
        if models.len() >= MAX_OPTIONS
            || !valid_id(id)
            || !seen.insert(id)
            || label.trim().is_empty()
            || label.len() > 256
            || label.chars().any(char::is_control)
        {
            return Err(malformed());
        }
        models.push(ModelDescriptor {
            id: id.into(),
            name: label.into(),
            description: None,
            context_window: None,
            reasoning: None,
        });
    }
    if models.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![ModelProvider {
        id: PROVIDER.into(),
        name: "Antigravity".into(),
        models,
    }])
}

#[derive(Clone, Default)]
pub(crate) struct Catalog {
    pub model: Option<Selection>,
    exact_variants: bool,
    pub effort: Option<Selection>,
    pub mode: Option<Selection>,
}

#[derive(Clone)]
pub(crate) struct Selection {
    config_id: Option<String>,
    pub current: String,
    choices: Vec<Choice>,
}

#[derive(Clone)]
struct Choice {
    id: String,
    name: String,
    description: Option<String>,
}

impl Selection {
    pub(crate) fn offers(&self, id: &str) -> bool {
        self.choices.iter().any(|choice| choice.id == id)
    }
    fn variant_for(&self, model: &str, effort: &str) -> Option<&str> {
        let combined = format!("{model}-{effort}");
        self.choices
            .iter()
            .find(|choice| choice.id == combined)
            .map(|choice| choice.id.as_str())
    }

    pub(crate) fn mutation(
        &self,
        session: &str,
        value: &str,
        field: Field,
    ) -> Result<(&'static str, Value), RuntimeError> {
        if !self.choices.iter().any(|choice| choice.id == value) {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Requested Antigravity selection is not in the native catalog",
            ));
        }
        if let Some(id) = &self.config_id {
            return Ok((
                "session/set_config_option",
                json!({"sessionId":session,"configId":id,"value":value}),
            ));
        }
        match field {
            Field::Model => Ok((
                "session/set_model",
                json!({"sessionId":session,"modelId":value}),
            )),
            Field::Mode => Ok((
                "session/set_mode",
                json!({"sessionId":session,"modeId":value}),
            )),
            Field::Effort => Err(error(
                RuntimeErrorKind::Unsupported,
                "No independent Antigravity effort selection",
            )),
        }
    }

    pub(crate) fn descriptions(&self) -> String {
        self.choices
            .iter()
            .map(|choice| format!("{} — {}", choice.id, choice.name))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Mode,
    Model,
    Effort,
}

impl Catalog {
    pub(crate) fn from_setup(value: &Value) -> Self {
        let mut catalog = Self {
            model: legacy(
                value.get("models"),
                "currentModelId",
                "availableModels",
                "modelId",
            ),
            mode: legacy(value.get("modes"), "currentModeId", "availableModes", "id"),
            exact_variants: false,
            effort: None,
        };
        if let Some(config) = value.get("configOptions").and_then(Value::as_array) {
            if let (Some(variants), Some(model), Some(effort)) = (
                &catalog.model,
                config_selection(config, "model"),
                config_selection(config, "thought_level"),
            ) {
                catalog.exact_variants = variants.variant_for(&model.current, &effort.current)
                    == Some(variants.current.as_str());
            }
            catalog.apply_config(config);
        }
        catalog
    }

    pub(crate) fn apply_config(&mut self, options: &[Value]) {
        let model = config_selection(options, "model");
        let mode = config_selection(options, "mode");
        if self.exact_variants {
            if let Some(variants) = &mut self.model {
                let current = model.as_ref().and_then(|model| {
                    let mut efforts = config_entries(options, "thought_level").peekable();
                    if efforts.peek().is_none() {
                        variants
                            .offers(&model.current)
                            .then_some(model.current.as_str())
                    } else {
                        let effort = parse_config_selection(efforts)?;
                        variants.variant_for(&model.current, &effort.current)
                    }
                });
                if let Some(id) = current {
                    variants.current = id.to_owned();
                } else {
                    self.model = None;
                }
            }
        } else if model.is_some()
            || self
                .model
                .as_ref()
                .is_some_and(|model| model.config_id.is_some())
        {
            self.model = model;
        }
        if mode.is_some()
            || self
                .mode
                .as_ref()
                .is_some_and(|mode| mode.config_id.is_some())
        {
            self.mode = mode;
        }
        self.effort = if self.exact_variants {
            None
        } else {
            config_selection(options, "thought_level")
        };
    }

    pub(crate) fn route(&self) -> Option<ModelSelection> {
        Some(ModelSelection {
            provider: PROVIDER.into(),
            model: self.model.as_ref()?.current.clone(),
            reasoning_effort: self.effort.as_ref().map(|effort| effort.current.clone()),
        })
    }

    pub(crate) fn confirms(&self, requested: &ModelSelection) -> bool {
        requested.provider == PROVIDER
            && self
                .model
                .as_ref()
                .is_some_and(|model| model.current == requested.model)
            && requested.reasoning_effort.as_ref().is_none_or(|requested| {
                self.effort.as_ref().is_some_and(|effort| {
                    &effort.current == requested
                        && effort.choices.iter().any(|choice| &choice.id == requested)
                })
            })
    }

    pub(crate) fn models(&self) -> CatalogEvent {
        let providers = self
            .model
            .as_ref()
            .map(|model| ModelProvider {
                id: PROVIDER.into(),
                name: "Antigravity".into(),
                models: model
                    .choices
                    .iter()
                    .map(|choice| ModelDescriptor {
                        id: choice.id.clone(),
                        name: choice.name.clone(),
                        description: choice.description.clone(),
                        context_window: None,
                        // The session reports effort only for the currently selected model.
                        reasoning: (choice.id == model.current)
                            .then(|| {
                                self.effort.as_ref().map(|effort| ModelReasoning {
                                    efforts: effort
                                        .choices
                                        .iter()
                                        .map(|choice| ReasoningEffort {
                                            id: choice.id.clone(),
                                            name: choice.name.clone(),
                                            description: choice.description.clone(),
                                        })
                                        .collect(),
                                    default_effort: None,
                                })
                            })
                            .flatten(),
                    })
                    .collect(),
            })
            .into_iter()
            .collect();
        CatalogEvent::Models {
            providers,
            current: self.route(),
        }
    }

    pub(crate) fn get(&self, field: Field) -> Option<&Selection> {
        match field {
            Field::Model => self.model.as_ref(),
            Field::Effort => self.effort.as_ref(),
            Field::Mode => self.mode.as_ref(),
        }
    }

    pub(crate) fn apply_mutation(
        &mut self,
        field: Field,
        method: &str,
        target: &str,
        value: &Value,
    ) -> Result<(), RuntimeError> {
        if method == "session/set_config_option" {
            self.apply_config(
                value
                    .get("configOptions")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        error(
                            RuntimeErrorKind::Uncertain,
                            "ACP configuration mutation did not return the updated catalog",
                        )
                    })?,
            );
            if self
                .get(field)
                .is_none_or(|selected| selected.current != target)
            {
                return Err(error(
                    RuntimeErrorKind::Uncertain,
                    "ACP did not confirm the requested selection",
                ));
            }
        } else {
            let selection = match (field, method) {
                (Field::Mode, "session/set_mode") => &mut self.mode,
                (Field::Model, "session/set_model") => &mut self.model,
                _ => return Err(error(RuntimeErrorKind::Uncertain, "Unexpected ACP setter")),
            };
            if !selection.as_ref().is_some_and(|s| s.offers(target))
                || !(value.is_null() || value.as_object().is_some_and(|object| object.is_empty()))
            {
                return Err(error(
                    RuntimeErrorKind::Uncertain,
                    "Unexpected ACP selection response",
                ));
            }
            selection.as_mut().expect("verified selection").current = target.into();
            if matches!(field, Field::Model) {
                self.effort = None;
            }
        }
        Ok(())
    }
}

#[test]
fn combined_route_needs_an_advertised_variant_after_config_update() {
    let options = |model: &str| {
        [
            json!({"id":"model","type":"select","currentValue":model,"options":[{"value":model,"name":"Model"}]}),
            json!({"id":"thought_level","type":"select","currentValue":"high","options":[{"value":"high","name":"High"}]}),
        ]
    };
    let mut catalog = Catalog::from_setup(&json!({
        "models":{"currentModelId":"m-high","availableModels":[{"modelId":"m-high","name":"M"},{"modelId":"n-high","name":"N"},{"modelId":"bare","name":"Bare model"}]},
        "configOptions":options("m")
    }));
    catalog.apply_config(&options("n"));
    let selected = catalog.route().unwrap();
    assert_eq!(selected.model, "n-high");
    let [bare, effort] = options("bare");
    let [unadvertised, _] = options("not-in-catalog");
    let malformed = json!({"id":"thought_level","type":"select","currentValue":null});
    let wrong_type = json!({"id":"effort","category":"thought_level","type":"boolean"});
    for update in [
        vec![unadvertised],
        vec![bare.clone(), effort.clone()],
        vec![bare.clone(), malformed],
        vec![bare.clone(), wrong_type.clone()],
        vec![bare, effort, wrong_type],
    ] {
        let mut updated = catalog.clone();
        updated.apply_config(&update);
        assert!(
            updated.route().is_none(),
            "accepted invalid update: {update:?}"
        );
    }
}

fn config_entries<'a>(options: &'a [Value], category: &'a str) -> impl Iterator<Item = &'a Value> {
    options.iter().filter(move |op| {
        op.get("category").and_then(Value::as_str) == Some(category)
            || op.get("id").and_then(Value::as_str) == Some(category)
    })
}

fn config_selection(options: &[Value], category: &str) -> Option<Selection> {
    parse_config_selection(config_entries(options, category).filter(|op| op["type"] == "select"))
}

fn parse_config_selection<'a>(mut entries: impl Iterator<Item = &'a Value>) -> Option<Selection> {
    let entry = entries.next()?;
    if entry["type"] != "select" || entries.next().is_some() {
        return None;
    }
    let id = entry.get("id")?.as_str()?.to_owned();
    if !valid_id(&id) {
        return None;
    }
    let current = entry.get("currentValue")?.as_str()?;
    let available = entry.get("options")?.as_array()?;
    let choices =
        available.iter().flat_map(
            |value| match value.get("options").and_then(Value::as_array) {
                Some(group) => group.as_slice(),
                None => std::slice::from_ref(value),
            },
        );
    selection(Some(id), current, choices, "value")
}

fn legacy(value: Option<&Value>, current: &str, choices: &str, id_key: &str) -> Option<Selection> {
    let value = value?;
    selection(
        None,
        value.get(current)?.as_str()?,
        value.get(choices)?.as_array()?.iter(),
        id_key,
    )
}

fn selection<'a>(
    config_id: Option<String>,
    current: &str,
    choices: impl Iterator<Item = &'a Value>,
    id_key: &str,
) -> Option<Selection> {
    if !valid_id(current) {
        return None;
    }
    let mut ids = HashSet::new();
    let mut result = Vec::new();
    for entry in choices {
        let id = entry.get(id_key)?.as_str()?;
        if result.len() >= MAX_OPTIONS || !valid_id(id) || !ids.insert(id) {
            return None;
        }
        result.push(Choice {
            id: id.into(),
            name: bounded(entry.get("name").and_then(Value::as_str).unwrap_or(id), 256),
            description: entry
                .get("description")
                .and_then(Value::as_str)
                .map(|s| bounded(s, 1024)),
        });
    }
    Some(Selection {
        config_id,
        current: current.into(),
        choices: result,
    })
}
