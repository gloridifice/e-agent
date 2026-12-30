use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

pub const FILE: &str = ".eagent/actions.toml";
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Command,
    Process,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Animation {
    #[default]
    Spin,
    Pulse,
    None,
}

#[derive(PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub command: String,
    #[serde(default)]
    pub cwd: PathBuf,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub icon: Option<String>,
    pub running_icon: Option<String>,
    pub stop_icon: Option<String>,
    #[serde(default)]
    pub running_animation: Animation,
}

impl Action {
    pub fn same_execution(&self, other: &Self) -> bool {
        self.name == other.name
            && self.kind == other.kind
            && self.command == other.command
            && self.cwd == other.cwd
            && self.env == other.env
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.trim().is_empty() && !self.name.contains(char::is_control),
            "invalid name"
        );
        ensure!(
            !self.command.trim().is_empty() && !self.command.contains('\0'),
            "invalid command"
        );
        ensure!(
            self.cwd
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
                && !self.cwd.as_os_str().as_encoded_bytes().contains(&0),
            "cwd must be relative to the workspace"
        );
        for (k, v) in &self.env {
            ensure!(
                !k.is_empty() && !k.contains(['=', '\0']) && !v.contains('\0'),
                "invalid environment entry"
            );
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    actions: Vec<toml::Value>,
}

#[derive(Default)]
pub(super) struct Config {
    pub actions: Vec<Arc<Action>>,
    pub errors: Vec<String>,
}

impl Config {
    fn parse(text: &str) -> Result<Self> {
        let file: File = toml::from_str(text).map_err(|error: toml::de::Error| {
            let line = error.span().map_or(1, |span| {
                text.bytes()
                    .take(span.start)
                    .filter(|b| *b == b'\n')
                    .count()
                    + 1
            });
            anyhow::anyhow!("line {line}: {}", error.message())
        })?;
        let mut result = Self::default();
        let mut names = HashSet::new();
        for (index, item) in file.actions.into_iter().enumerate() {
            let parse = || -> Result<Action> {
                let action: Action = item.try_into()?;
                action.validate()?;
                ensure!(
                    names.insert(action.name.clone()),
                    "duplicate name: {}",
                    action.name
                );
                Ok(action)
            };
            match parse() {
                Ok(action) => result.actions.push(Arc::new(action)),
                Err(error) => result
                    .errors
                    .push(format!("actions[{}]: {error}", index + 1)),
            }
        }
        Ok(result)
    }

    pub fn load(root: &Path, previous: &mut Option<Result<String, String>>) -> Option<Self> {
        let source = read(&root.join(FILE)).map_err(|e| e.to_string());
        if previous.as_ref() == Some(&source) {
            return None;
        }
        let result = match &source {
            Ok(text) if text.trim().is_empty() => Self::default(),
            Ok(text) => Self::parse(text).unwrap_or_else(|e| Self {
                errors: vec![e.to_string()],
                ..Default::default()
            }),
            Err(message) => Self {
                errors: vec![message.clone()],
                ..Default::default()
            },
        };
        *previous = Some(source);
        Some(result)
    }
}

fn read(path: &Path) -> Result<String> {
    let meta = match path.metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        other => other?,
    };
    ensure!(meta.is_file(), "expected a regular file");
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= MAX_BYTES,
        "configuration exceeds 256 KiB"
    );
    Ok(text)
}
