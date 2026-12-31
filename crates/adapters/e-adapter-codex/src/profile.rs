use std::{io::Read, path::PathBuf};

use e_runtime::{agent::ModelSelection, RuntimeError, RuntimeErrorKind::Rejected};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::protocol::valid_id;

/// A user configuration name, never a path supplied by a tool.
#[derive(Clone)]
pub struct CodexProfile(String);

impl CodexProfile {
    pub fn named(name: String) -> Result<Self, RuntimeError> {
        if !identifier(&name) {
            return Err(reject(
                "Invalid Codex profile name; use letters, digits, '-' or '_'",
            ));
        }
        Ok(Self(name))
    }

    pub(crate) async fn load(&self) -> Result<Routing, RuntimeError> {
        let home = match std::env::var_os("CODEX_HOME").filter(|s| !s.is_empty()) {
            Some(path) => PathBuf::from(path),
            None => std::env::home_dir()
                .ok_or_else(|| reject("Cannot locate Codex home"))?
                .join(".codex"),
        };
        if !home.is_absolute() {
            return Err(reject("Codex profile requires an absolute CODEX_HOME"));
        }
        let path = home.join(format!("{}.config.toml", self.0));
        tokio::task::spawn_blocking(move || {
            const MAX: u64 = 256 * 1024;
            let unavailable =
                || reject("Cannot read Codex profile <name>.config.toml in Codex home");
            let meta = path.symlink_metadata().map_err(|_| unavailable())?;
            if !meta.is_file() || meta.len() > MAX {
                return Err(reject("Expected a regular Codex profile up to 256 KiB"));
            }
            let mut source = String::new();
            std::fs::File::open(path)
                .map_err(|_| unavailable())?
                .take(MAX + 1)
                .read_to_string(&mut source)
                .map_err(|_| unavailable())?;
            if source.len() as u64 > MAX {
                return Err(reject("Codex profile exceeds 256 KiB"));
            }
            Routing::parse(&source)
        })
        .await
        .map_err(|_| reject("Codex profile loading failed"))?
    }
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn reject(message: &'static str) -> RuntimeError {
    RuntimeError::new(Rejected, message)
}

#[derive(Deserialize)]
pub(crate) struct Routing {
    model_provider: String,
    model: Option<String>,
    model_reasoning_effort: Option<String>,
    #[serde(default)]
    model_providers: toml::Table,
}

impl Routing {
    fn parse(source: &str) -> Result<Self, RuntimeError> {
        // Parser diagnostics can quote unrelated credentials from the input.
        let mut route: Self = toml::from_str(source).map_err(|_| {
            reject("Invalid Codex profile; specify model_provider in <name>.config.toml")
        })?;
        if !identifier(&route.model_provider)
            || route.model.as_deref().is_some_and(|s| !valid_id(s))
            || route
                .model_reasoning_effort
                .as_deref()
                .is_some_and(|s| !identifier(s))
        {
            return Err(reject("Invalid Codex profile provider, model or effort"));
        }
        route
            .model_providers
            .retain(|name, _| name == route.model_provider);
        if let Some(definition) = route.model_providers.get(&route.model_provider) {
            let table = definition
                .as_table()
                .ok_or_else(|| reject("Invalid Codex profile provider definition"))?;
            if !table
                .get("base_url")
                .and_then(toml::Value::as_str)
                .is_some_and(valid_id)
                || !table.iter().all(|(key, value)| match key.as_str() {
                    "name" | "base_url" | "env_key" | "env_key_instructions" => value.is_str(),
                    "wire_api" => value.as_str() == Some("responses"),
                    "requires_openai_auth" | "supports_websockets" => value.is_bool(),
                    "request_max_retries"
                    | "stream_max_retries"
                    | "stream_idle_timeout_ms"
                    | "websocket_connect_timeout_ms" => value.is_integer(),
                    _ => false,
                })
            {
                return Err(reject("Unsupported Codex profile provider; use a Responses base_url and environment-based authentication"));
            }
        }
        Ok(route)
    }

    pub(crate) fn configure(&self, params: &mut Value) {
        params["modelProvider"] = json!(self.model_provider);
        if let Some(model) = &self.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &self.model_reasoning_effort {
            params["config"]["model_reasoning_effort"] = json!(effort);
        }
        if !self.model_providers.is_empty() {
            params["config"]["model_providers"] = json!(self.model_providers);
        }
    }

    pub(crate) fn confirms(&self, actual: &ModelSelection) -> bool {
        self.model_provider == actual.provider
            && self
                .model
                .as_ref()
                .is_none_or(|model| model == &actual.model)
            && self
                .model_reasoning_effort
                .as_ref()
                .is_none_or(|effort| Some(effort) == actual.reasoning_effort.as_ref())
    }

    pub(crate) fn thread_only(&self) -> bool {
        !self.model_providers.is_empty()
    }
}
