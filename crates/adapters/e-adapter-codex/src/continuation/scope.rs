use std::{path::Path, process::Stdio, time::Duration};

use e_runtime::{HostMcpServer, RuntimeError};
use serde_json::{json, Value};
use tokio::{io::AsyncReadExt, time::timeout};

use super::{hash, VERSION};
use crate::{same_workspace, wire::Exchange};

#[derive(Clone)]
pub(crate) struct Profile {
    pub scope: [u8; 32],
    pub tools: Option<[u8; 16]>,
    workspace: [u8; 32],
    home: std::path::PathBuf,
    provider: String,
}

impl Profile {
    pub(crate) async fn identify(
        wire: &mut impl Exchange,
        initialized: &Value,
        config: &Value,
        requirements: &Value,
        cwd: &Path,
        parent_scope: [u8; 32],
        resuming: bool,
    ) -> Result<Option<Self>, RuntimeError> {
        let cfg = &config["config"];
        let Some(provider) = cfg["model_provider"].as_str() else {
            return Ok(None);
        };
        let provider_config = &cfg["model_providers"][provider];
        let env_overrides = &cfg["shell_environment_policy"]["set"];
        // Account-bearing providers and native tool/memory integrations need
        // independent qualification. Do not open credentials or refresh auth.
        if !initialized["userAgent"].as_str().is_some_and(|ua| {
            ua.split_ascii_whitespace()
                .next()
                .and_then(|name| name.strip_prefix("eagent/"))
                == Some(VERSION)
        }) || cfg["history"]["persistence"] != "save-all"
            || !cfg["history"]["max_bytes"].is_null()
            || requirements.get("requirements") != Some(&Value::Null)
            || !["mcp_servers", "plugins", "marketplaces", "profiles"]
                .iter()
                .all(|k| cfg[*k].as_object().is_some_and(serde_json::Map::is_empty))
            || cfg["features"]["plugins"] != false
            || cfg["features"]["memories"] != false
            || cfg["skills"]["include_instructions"] != false
            || [
                "instructions",
                "developer_instructions",
                "model_instructions_file",
                "model_catalog_json",
                "experimental_instructions_file",
            ]
            .iter()
            .any(|name| !cfg[*name].is_null())
            || !(env_overrides.is_null()
                || env_overrides
                    .as_object()
                    .is_some_and(serde_json::Map::is_empty))
            || provider_config["wire_api"] != "responses"
            || provider_config["requires_openai_auth"] != false
            || provider_config["supports_websockets"] != false
            || !provider_config["base_url"].as_str().is_some_and(loopback)
            || !cfg["model_providers"]
                .as_object()
                .is_some_and(|providers| providers.len() == 1)
            || [
                "env_key",
                "experimental_bearer_token",
                "auth",
                "gateway_oauth",
                "aws",
                "credential_file",
                "http_headers",
                "env_http_headers",
                "query_params",
                "model_catalog_url",
                "usage_url",
            ]
            .iter()
            .any(|k| !provider_config[*k].is_null())
        {
            return Ok(None);
        }
        let Some(home) = initialized["codexHome"]
            .as_str()
            .map(Path::new)
            .filter(|p| p.is_absolute())
        else {
            return Ok(None);
        };
        let Ok(home) = tokio::fs::canonicalize(home).await else {
            return Ok(None);
        };
        let Some(workspace) = workspace(cwd).await else {
            return Ok(None);
        };
        let account = wire
            .exchange("account/read", json!({"refreshToken":false}))
            .await?;
        if account["requiresOpenaiAuth"] != false
            || account.get("account") != Some(&Value::Null)
            || !account["userId"].is_null()
            || !account["workspaceRouting"].is_null()
        {
            if resuming {
                return Err(RuntimeError::new(
                    e_runtime::RuntimeErrorKind::Rejected,
                    "Codex candidate account scope is not verified",
                ));
            }
            return Ok(None);
        }
        let scope = hash(json!([
            VERSION,
            parent_scope,
            home,
            workspace,
            cfg,
            requirements
        ]));
        Ok(Some(Self {
            scope,
            tools: None,
            workspace,
            home,
            provider: provider.to_owned(),
        }))
    }

    pub(crate) async fn thread(
        &self,
        thread: &Value,
        id: &str,
        cwd: &Path,
        loaded: bool,
    ) -> Option<[u8; 32]> {
        if thread["id"] != id
            || thread["sessionId"] != id
            || thread["historyMode"] != "paginated"
            || thread["ephemeral"] != false
            || thread["cliVersion"] != VERSION
            || thread["originator"] != "eagent"
            || thread["modelProvider"] != self.provider
            || thread["model"]
                .as_str()
                .is_none_or(|model| !crate::protocol::valid_id(model))
            || ![
                "parentThreadId",
                "forkedFromId",
                "attachedToThreadId",
                "extra",
                "daybreakEnabled",
            ]
            .iter()
            .all(|key| thread[*key].is_null())
            || !thread["turns"].as_array().is_some_and(Vec::is_empty)
            || (loaded
                && (thread["canAcceptDirectInput"] != true
                    || !local_environment(thread, cwd).await))
            || !same_workspace(cwd, Path::new(thread["cwd"].as_str()?)).await
        {
            return None;
        }
        Some(hash(json!([
            &thread["modelProvider"],
            &thread["model"],
            &thread["reasoningEffort"]
        ])))
    }

    // An index row can survive removal of the actual rollout. Only a negative
    // local metadata result is useful here; a path is never proof of context.
    pub(crate) async fn missing_rollout(&self, thread: &Value, id: &str) -> bool {
        let Some(path) = thread["path"].as_str().map(Path::new) else {
            return false;
        };
        let Some(file) = path.file_name().and_then(|s| s.to_str()) else {
            return false;
        };
        if thread["status"]["type"] != "notLoaded"
            || !file.starts_with("rollout-")
            || !file.ends_with(&format!("-{id}.jsonl"))
            || !file
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        {
            return false;
        }
        let home = e_agent_adapter::path::native(&self.home);
        let Ok(relative) = path.strip_prefix(home.join("sessions")) else {
            return false;
        };
        let mut dir = self.home.join("sessions");
        let mut parts = relative.iter();
        for length in [4, 2, 2] {
            let Some(part) = parts.next().and_then(|s| s.to_str()) else {
                return false;
            };
            if part.len() != length || !part.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            dir.push(part);
        }
        if parts.count() != 1 || tokio::fs::canonicalize(&dir).await.as_ref().ok() != Some(&dir) {
            return false;
        }
        tokio::fs::symlink_metadata(dir.join(file))
            .await
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    pub(crate) async fn still_in_workspace(&self, cwd: &Path) -> bool {
        workspace(cwd).await == Some(self.workspace)
    }

    pub(crate) async fn attachment(
        &mut self,
        wire: &mut impl Exchange,
        reply: &Value,
        host: &HostMcpServer,
        cwd: &Path,
    ) -> Result<bool, RuntimeError> {
        let thread = &reply["thread"];
        let Some(id) = thread["id"].as_str() else {
            return Ok(false);
        };
        if thread["status"]["type"] != "idle"
            || self.thread(thread, id, cwd, true).await.is_none()
            || !reply["instructionSources"]
                .as_array()
                .is_some_and(Vec::is_empty)
            || reply["multiAgentMode"] != "explicitRequestOnly"
            || !reply["activePermissionProfile"].is_null()
            || !reply["collaborationMode"]["settings"]["developer_instructions"].is_null()
            || !roots(&reply["runtimeWorkspaceRoots"], cwd).await
            || !self.still_in_workspace(cwd).await
        {
            return Ok(false);
        }
        self.tools = Self::mcp_tools(wire, id, host).await?;
        Ok(self.tools.is_some())
    }

    pub(crate) async fn mcp_tools(
        wire: &mut impl Exchange,
        id: &str,
        host: &HostMcpServer,
    ) -> Result<Option<[u8; 16]>, RuntimeError> {
        let response = wire
            .exchange(
                "mcpServerStatus/list",
                json!({"threadId":id,"limit":2,"detail":"toolsAndAuthOnly"}),
            )
            .await?;
        let Some([bridge]) = response["data"].as_array().map(Vec::as_slice) else {
            return Ok(None);
        };
        let valid = response["nextCursor"].is_null()
            && bridge["name"] == host.name
            && bridge["httpUrl"] == host.url
            && bridge["authStatus"] == "bearerToken"
            && bridge["runtimeStatus"] == "connected"
            && bridge["toolsError"].is_null()
            && bridge["environmentId"].is_null()
            && bridge["tools"].as_object().is_some_and(|tools| {
                tools.contains_key("e_history_read")
                    && tools.contains_key("e_history_search")
                    && tools.iter().all(|(name, value)| {
                        (name.starts_with("e_") || name == "resolve_model_alias")
                            && value["name"] == *name
                    })
            });
        Ok(valid.then(|| {
            hash(bridge["tools"].clone())[..16]
                .try_into()
                .expect("16-byte tool signature")
        }))
    }
}

async fn local_environment(thread: &Value, cwd: &Path) -> bool {
    let Some([env]) = thread["environments"].as_array().map(Vec::as_slice) else {
        return false;
    };
    env["environmentId"] == "local"
        && if let Some(path) = env["cwd"].as_str() {
            same_workspace(cwd, Path::new(path)).await
                && roots(&env["runtimeWorkspaceRoots"], cwd).await
        } else {
            false
        }
}

async fn roots(roots: &Value, cwd: &Path) -> bool {
    let Some([root]) = roots.as_array().map(Vec::as_slice) else {
        return false;
    };
    match root.as_str() {
        Some(root) => same_workspace(cwd, Path::new(root)).await,
        None => false,
    }
}

fn loopback(url: &str) -> bool {
    let Some((port, path)) = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|url| url.split_once('/'))
    else {
        return false;
    };
    port.parse::<u16>().is_ok_and(|port| port != 0)
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_' | b'.'))
}

async fn workspace(cwd: &Path) -> Option<[u8; 32]> {
    let canonical = tokio::fs::canonicalize(cwd).await.ok()?;
    let cwd = canonical.as_path();
    // Use the checkout's own Git directory, not the shared repository or its
    // mutable HEAD. This also works before the first commit.
    if [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_NAMESPACE",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        return None;
    }
    let mut git = false;
    for ancestor in cwd.ancestors() {
        match tokio::fs::symlink_metadata(ancestor.join(".git")).await {
            Ok(_) => {
                git = true;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    if !git {
        return Some(hash(json!(["directory", cwd])));
    }
    let output = git_output(cwd, &["rev-parse", "--show-toplevel", "--absolute-git-dir"]).await?;
    let mut lines = output.lines();
    let root = Path::new(lines.next()?);
    let git_dir = Path::new(lines.next()?);
    if lines.next().is_some() || !root.is_absolute() || !git_dir.is_absolute() {
        return None;
    }
    let root = tokio::fs::canonicalize(root).await.ok()?;
    let git_dir = tokio::fs::canonicalize(git_dir).await.ok()?;
    if !cwd.starts_with(&root) || !tokio::fs::metadata(&git_dir).await.ok()?.is_dir() {
        return None;
    }
    Some(hash(json!(["git", cwd, root, git_dir])))
}

async fn git_output(cwd: &Path, args: &[&str]) -> Option<String> {
    let executable = e_runtime::platform::find_executable("git")?;
    timeout(Duration::from_secs(2), async {
        let mut child = e_runtime::background_process::async_command(executable)
            .args(args)
            .current_dir(cwd)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut data = Vec::new();
        child
            .stdout
            .take()?
            .take(8193)
            .read_to_end(&mut data)
            .await
            .ok()?;
        if data.len() > 8192 || !child.wait().await.ok()?.success() {
            return None;
        }
        String::from_utf8(data).ok()
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn workspace_scope_tracks_git_dir_not_head() {
        let Some(git) = e_runtime::platform::find_executable("git") else {
            eprintln!("Git not available; skipping checkout identity test");
            return;
        };
        struct Temp(std::path::PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp = Temp(
            std::env::temp_dir().join(format!("e-codex-scope-{}-{stamp}", std::process::id())),
        );
        let checkout = temp.0.join("checkout");
        std::fs::create_dir_all(&checkout).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new(&git)
                .current_dir(&checkout)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", temp.0.join("nonexistent-config"))
                .env("GIT_CONFIG_SYSTEM", temp.0.join("nonexistent-config"))
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "--quiet", "--template="]);
        let unborn = workspace(&checkout)
            .await
            .expect("unborn checkout identity");
        for message in ["first", "second"] {
            git(&[
                "commit",
                "--quiet",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                message,
            ]);
            assert_eq!(workspace(&checkout).await, Some(unborn));
        }
        std::fs::rename(checkout.join(".git"), temp.0.join("git-dir")).unwrap();
        std::fs::write(checkout.join(".git"), "gitdir: ../git-dir\n").unwrap();
        assert_ne!(
            workspace(&checkout)
                .await
                .expect("retargeted checkout identity"),
            unborn
        );
    }
}
