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

use crate::native_process::OwnedProcess;

use super::{
    acp,
    catalog::{identity, label, MAX_MODELS},
};

const MAX_BYTES: u64 = 1024 * 1024;
const PATCH: &str = "cordis.patch.yml";

fn error(kind: Kind, message: &str) -> RuntimeError {
    RuntimeError::new(kind, message)
}

fn prepare() -> io::Result<(tempfile::TempDir, Vec<PathBuf>)> {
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
    // Even a config dump initializes or rewrites profile bookkeeping. Give
    // those writes a disposable root, and let the CLI compose the real user
    // layers in order via its read-only --patch arguments.
    for name in ["package.json", "compatibility.json"] {
        let file = match fs::File::open(profile.join(name)) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("DSH manifest too large"));
        }
        fs::write(staged.join(name), bytes)?;
    }
    let mut patches = Vec::new();
    for path in [profile.join(PATCH), home.join(PATCH)] {
        if path.try_exists()? {
            patches.push(path);
        }
    }
    Ok((scratch, patches))
}

pub(crate) async fn discover_models(
    cwd: &Path,
    executable: Option<PathBuf>,
) -> Result<Vec<ModelProvider>, RuntimeError> {
    let (executable, (scratch, patches)) = timeout(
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
    let mut cmd = acp::command(&executable, cwd);
    cmd.arg("--dump-config")
        .env("DSH_HOME", scratch.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for patch in patches {
        cmd.arg("--patch").arg(patch);
    }
    let mut process = OwnedProcess::spawn(cmd)
        .map_err(|_| error(Kind::Transport, "Cannot start DSH profile discovery"))?;
    let mut pipe = process
        .child
        .stdout
        .take()
        .expect("piped stdout")
        .take(MAX_BYTES + 1);
    let mut bytes = Vec::new();
    let read = timeout(Duration::from_secs(20), async {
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
