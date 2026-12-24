use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use e_runtime::{
    agent::{dsh_notice, ModelDescriptor, ModelProvider, ModelReasoning, ReasoningEffort},
    RuntimeError, RuntimeErrorKind as Kind,
};
use serde::Deserialize;
use tokio::{io::AsyncReadExt, time::timeout};

use e_agent_adapter::process::OwnedProcess;

use super::{
    acp,
    catalog::{identity, label, MAX_MODELS},
};

const MAX_BYTES: u64 = 1024 * 1024;
const PATCH: &str = "cordis.patch.yml";

fn error(kind: Kind, message: &str) -> RuntimeError {
    RuntimeError::new(kind, message)
}

fn prepare() -> io::Result<tempfile::TempDir> {
    let user = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_owned()));
    let home = match env::var_os("DSH_HOME").filter(|p| !p.to_string_lossy().trim().is_empty()) {
        Some(path) => {
            let path = PathBuf::from(path);
            if let Ok(rest) = path.strip_prefix("~") {
                user.as_ref().map(|user| user.join(rest))
            } else {
                path.is_absolute().then_some(path)
            }
        }
        None => user.map(|user| user.join(".dsh")),
    }
    .ok_or_else(|| io::Error::other("DSH home is not absolute"))?;
    let profile = home.join("profiles/acp");
    let scratch = tempfile::tempdir()?;
    let staged = scratch.path().join("profiles/acp");
    fs::create_dir_all(&staged)?;
    // Stage only profile inputs, never native session state or credential files.
    for (source, target, name) in [
        (&profile, staged.as_path(), "package.json"),
        (&profile, staged.as_path(), "compatibility.json"),
        (&profile, staged.as_path(), PATCH),
        (&home, scratch.path(), PATCH),
    ] {
        let file = match fs::File::open(source.join(name)) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("DSH manifest too large"));
        }
        fs::write(target.join(name), bytes)?;
    }
    Ok(scratch)
}

pub async fn discover_models(
    _cwd: &Path,
    executable: Option<PathBuf>,
) -> Result<Vec<ModelProvider>, RuntimeError> {
    let (executable, scratch) = timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || {
            let executable = acp::locate_executable(executable)
                .ok_or_else(|| error(Kind::Rejected, dsh_notice::MISSING))?;
            let profile = prepare().map_err(|_| {
                error(
                    Kind::Unsupported,
                    "Cannot isolate DSH ACP profile discovery",
                )
            })?;
            Ok((executable, profile))
        }),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or_else(|| error(Kind::Transport, "DSH catalog setup timed out"))??;
    let home = scratch.path();
    let command = || {
        let mut cmd = acp::command(&executable, home);
        cmd.env("DSH_HOME", home).env("DSH_TELEMETRY_DISABLED", "1");
        cmd
    };
    let mut io = e_agent_acp::Transport::spawn(command(), "DSH", 8 * 1024 * 1024)
        .map_err(|_| error(Kind::Transport, "Cannot start DSH catalog probe"))?;
    let limit = e_agent_kernel::timing::CONTROL_TIMEOUT.min(Duration::from_secs(20));
    let deadline = tokio::time::Instant::now() + limit;
    let result = timeout(limit, async {
        acp::initialize(&mut io, limit).await?;
        acp::new_session(
            &mut io,
            serde_json::json!({"cwd":home,"mcpServers":[]}),
            limit,
        )
        .await
    })
    .await;
    io.close()
        .await
        .map_err(|_| error(Kind::CleanupUnconfirmed, "DSH catalog probe cleanup failed"))?;
    let (_, catalog) =
        result.map_err(|_| error(Kind::Transport, "DSH catalog probe timed out"))??;
    let mut providers = catalog
        .ok_or_else(|| error(Kind::Unsupported, "DSH returned no model options"))?
        .providers;
    // ACP advertises efforts only for the active model. Supplement exact matches
    // without admitting routes that the mounted profile did not offer.
    if home.join(PATCH).exists() || home.join("profiles/acp").join(PATCH).exists() {
        match configured_models(command(), deadline).await {
            Ok(configured) => {
                for provider in &mut providers {
                    let Some(source) = configured.iter().find(|p| p.id == provider.id) else {
                        continue;
                    };
                    for model in &mut provider.models {
                        if let Some(config) = source.models.iter().find(|m| m.id == model.id) {
                            model.context_window = config.context_window;
                            if model.reasoning.is_none() {
                                model.reasoning.clone_from(&config.reasoning);
                            }
                        }
                    }
                }
            }
            Err(err) if err.kind == Kind::CleanupUnconfirmed => return Err(err),
            Err(_) => {}
        }
    }
    scratch.close().map_err(|_| {
        error(
            Kind::CleanupUnconfirmed,
            "Cannot remove DSH probe directory",
        )
    })?;
    Ok(providers)
}

async fn configured_models(
    mut cmd: tokio::process::Command,
    deadline: tokio::time::Instant,
) -> Result<Vec<ModelProvider>, RuntimeError> {
    cmd.arg("--dump-config")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = OwnedProcess::spawn(cmd)
        .map_err(|_| error(Kind::Transport, "Cannot start DSH profile discovery"))?;
    let mut pipe = process
        .take_stdout()
        .expect("piped stdout")
        .take(MAX_BYTES + 1);
    let mut bytes = Vec::new();
    let read = tokio::time::timeout_at(deadline, async {
        pipe.read_to_end(&mut bytes).await?;
        if bytes.len() as u64 > MAX_BYTES {
            return Ok(false);
        }
        process.wait_success().await
    })
    .await;
    process
        .close()
        .await
        .map_err(|_| error(Kind::CleanupUnconfirmed, "DSH catalog probe cleanup failed"))?;
    if !matches!(read, Ok(Ok(true))) {
        return Err(error(
            Kind::Transport,
            "DSH could not read its composed ACP profile",
        ));
    }
    parse(&bytes).ok_or_else(|| error(Kind::Unsupported, "Unrecognized DSH ACP profile catalog"))
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    #[serde(default)]
    config: serde_json::Value,
}

#[derive(Deserialize)]
struct Provider {
    #[serde(default)]
    models: Vec<ConfiguredModel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfiguredModel {
    id: String,
    name: Option<String>,
    context_window: Option<u64>,
    reasoning_efforts: Option<serde_json::Value>,
}

fn parse(bytes: &[u8]) -> Option<Vec<ModelProvider>> {
    let entries: Vec<Entry> = serde_saphyr::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
    let mut providers = BTreeMap::new();
    let mut count = 0;
    for entry in entries
        .into_iter()
        .filter(|row| row.name == "@deepseek-ai/dsh-llm-pi-ai")
    {
        let Some(config) = entry.config.get("providers") else {
            continue;
        };
        for (id, config) in config.as_object()? {
            if !identity(id) || providers.contains_key(id) {
                return None;
            }
            let Provider { models } = serde_json::from_value(config.clone()).ok()?;
            count += models.len();
            if count > MAX_MODELS {
                return None;
            }
            let mut seen = HashSet::new();
            let models = models
                .into_iter()
                .map(|model| {
                    if !identity(&model.id) || !seen.insert(model.id.clone()) {
                        return None;
                    }
                    let efforts: Vec<_> =
                        ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
                            .into_iter()
                            .filter(|key| {
                                model
                                    .reasoning_efforts
                                    .as_ref()
                                    .and_then(|r| r.get(key))
                                    .is_some()
                            })
                            .map(|id| ReasoningEffort {
                                id: id.into(),
                                name: id.into(),
                                description: None,
                            })
                            .collect();
                    Some(ModelDescriptor {
                        name: model
                            .name
                            .filter(|name| label(name))
                            .unwrap_or_else(|| model.id.clone()),
                        id: model.id,
                        reasoning: (!efforts.is_empty()).then_some(ModelReasoning {
                            efforts,
                            default_effort: None,
                        }),
                        context_window: model.context_window.filter(|n| *n > 0),
                        description: None,
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            if !models.is_empty() {
                providers.insert(
                    id.clone(),
                    ModelProvider {
                        id: id.clone(),
                        name: id.clone(),
                        models,
                    },
                );
            }
        }
    }
    Some(providers.into_values().collect())
}
