use std::{
    io::Write,
    path::{Path, PathBuf},
};

use e_runtime::{
    model_preferences::{
        unique_backend_scope, unique_marked_route, ModelDefaultEfforts, ModelMarks,
    },
    BackendId,
};
use serde::{de::IgnoredAny, Deserialize, Serialize};

#[derive(Default, Deserialize)]
struct Preferences {
    #[serde(default)]
    runtime_models: Vec<BackendPreferences>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackendPreferences {
    backend: String,
    #[serde(default)]
    model_marks: ModelMarks,
    #[serde(default)]
    model_default_efforts: ModelDefaultEfforts,
    #[serde(default, rename = "prompt_macros")]
    _prompt_macros: Option<IgnoredAny>,
}

#[derive(Serialize)]
struct Alias<'a> {
    letter: char,
    agent: &'static str,
    provider: &'a str,
    model: &'a str,
    thinking: Option<&'a str>,
}

impl Preferences {
    fn scope(&self, agent: BackendId) -> Option<&BackendPreferences> {
        unique_backend_scope(&self.runtime_models, agent, |scope| &scope.backend)
            .ok()
            .flatten()
    }

    fn aliases(&self) -> Vec<Alias<'_>> {
        ('a'..='z')
            .filter_map(|letter| {
                let (agent, mark) = unique_marked_route(letter, |agent| {
                    self.scope(agent).map(|scope| &scope.model_marks)
                })?;
                Some(Alias {
                    letter,
                    agent: agent.name(),
                    provider: &mark.provider,
                    model: &mark.model,
                    thinking: self
                        .scope(agent)?
                        .model_default_efforts
                        .get(&mark.provider, &mark.model),
                })
            })
            .collect()
    }
}

pub(crate) async fn resolve(letter: char) -> anyhow::Result<(String, String, Option<String>)> {
    let text = tokio::fs::read_to_string(config_dir().join("config.toml")).await?;
    let prefs: Preferences = toml::from_str(&text)
        .map_err(|_| anyhow::anyhow!("Cannot read model marks from invalid configuration"))?;
    let alias = prefs
        .aliases()
        .into_iter()
        .find(|a| a.letter == letter)
        .ok_or_else(|| anyhow::anyhow!("Missing or ambiguous model letter"))?;
    Ok((
        alias.agent.into(),
        format!("{}/{}", alias.provider, alias.model),
        alias.thinking.map(str::to_owned),
    ))
}

pub(crate) fn config_dir() -> PathBuf {
    crate::storage::config_root().unwrap_or_else(|| PathBuf::from(".e"))
}

pub(crate) struct Snapshot {
    directory: tempfile::TempDir,
    path: PathBuf,
    config: PathBuf,
    source: Option<String>,
    current: Vec<u8>,
}

impl Snapshot {
    pub(crate) async fn new() -> anyhow::Result<Self> {
        Self::from_config_path(config_dir().join("config.toml")).await
    }

    async fn from_config_path(config: PathBuf) -> anyhow::Result<Self> {
        let directory = tokio::task::spawn_blocking(tempfile::tempdir).await??;
        let mut snapshot = Self {
            path: directory.path().join("model-aliases.json"),
            directory,
            config,
            source: None,
            current: Vec::new(),
        };
        snapshot.refresh().await?;
        Ok(snapshot)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) async fn refresh(&mut self) -> anyhow::Result<()> {
        // Compare contents so rapid edits and same-size replacements are not missed.
        let source = tokio::fs::read_to_string(&self.config).await.ok();
        if !self.current.is_empty() && source == self.source {
            return Ok(());
        }
        let preferences = source
            .as_deref()
            .and_then(|text| toml::from_str::<Preferences>(text).ok())
            .unwrap_or_default();
        let data = serde_json::to_vec(&preferences.aliases())?;
        if data != self.current {
            let directory = self.directory.path().to_owned();
            let path = self.path.clone();
            self.current = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                let mut file = tempfile::NamedTempFile::new_in(directory)?;
                file.write_all(&data)?;
                file.persist(path)?;
                Ok(data)
            })
            .await??;
        }
        self.source = source;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn alias_snapshot_refreshes_only_qualified_unambiguous_routes() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        let fixture = r#"
model_marks = [{ letter = "l", provider = "legacy", model = "m" }]
model_default_efforts = [{ provider = "p", model = "m", effort = "low" }]

[[runtime_models]]
backend = "pi"
model_marks = [
  { letter = "a", provider = "p", model = "m" },
  { letter = "b", provider = "q", model = "m" },
  { letter = "c", provider = "P", model = "m" },
]
model_default_efforts = [{ provider = "p", model = "m", effort = "high" }]
prompt_macros = [{ id = "x", prompt = "Review" }]

[[runtime_models]]
backend = "codex"
model_marks = [{ letter = "a", provider = "p", model = "m" }]

[[runtime_models]]
backend = "antigravity"
model_marks = [{ letter = "b", provider = "r", model = "m" }]

[[runtime_models]]
backend = "antigravity"
model_marks = [{ letter = "d", provider = "r", model = "m" }]

[[runtime_models]]
backend = "unknown"
model_marks = [{ letter = "c", provider = "r", model = "m" }]
"#;
        tokio::fs::write(&config, fixture).await.unwrap();
        let mut snapshot = Snapshot::from_config_path(config.clone()).await.unwrap();
        let entries = |snapshot: &Snapshot| -> Value {
            serde_json::from_slice(&std::fs::read(snapshot.path()).unwrap()).unwrap()
        };
        assert_eq!(
            entries(&snapshot),
            json!([
                {"letter":"b","agent":"pi","provider":"q","model":"m","thinking":null},
                {"letter":"c","agent":"pi","provider":"P","model":"m","thinking":null}
            ])
        );

        tokio::fs::write(
            &config,
            fixture.replace("backend = \"codex\"", "backend = \"other\""),
        )
        .await
        .unwrap();
        snapshot.refresh().await.unwrap();
        assert_eq!(
            entries(&snapshot),
            json!([
                {"letter":"a","agent":"pi","provider":"p","model":"m","thinking":"high"},
                {"letter":"b","agent":"pi","provider":"q","model":"m","thinking":null},
                {"letter":"c","agent":"pi","provider":"P","model":"m","thinking":null}
            ])
        );

        tokio::fs::write(&config, fixture.replace("effort = \"high\"", "effort = 42"))
            .await
            .unwrap();
        snapshot.refresh().await.unwrap();
        assert_eq!(entries(&snapshot), json!([]));
    }
}
