//! Same-user editor for Workspace Bot behavior, independent of tool permissions.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_MODULE_BYTES: usize = 16_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Group {
    Fixed,
    Behavior,
    Assignments,
    Custom,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Module {
    pub id: String,
    pub title: String,
    pub group: Group,
    pub builtin: String,
}

/// An absent entry inherits the next layer. A disabled entry keeps any edited text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Override {
    pub enabled: bool,
    pub text: Option<String>,
}

pub type Layer = BTreeMap<String, Override>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub global: Layer,
    pub local: Layer,
}

impl Settings {
    pub fn effective(&self, id: &str) -> Option<&Override> {
        self.local.get(id).or_else(|| self.global.get(id))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub before: Settings,
    pub after: Settings,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Action {
    Load,
    Preview(Settings),
    Save(Edit),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub action: Action,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub modules: Vec<Module>,
    pub settings: Settings,
    pub preview: String,
}
