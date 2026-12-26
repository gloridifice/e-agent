//! Pi RPC launch profiles and native command preparation.

use e_runtime::{BackendId, ExecutionBoundary, RuntimeError, RuntimeErrorKind};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectTrust {
    Native,
    Approve,
    Reject,
}

const APP_BRIDGE_URL: &str = "EAGENT_APP_BRIDGE_URL";
const APP_BRIDGE_TOKEN: &str = "EAGENT_APP_BRIDGE_TOKEN";
const APP_BRIDGE_BOT: &str = "EAGENT_APP_BRIDGE_BOT";
const APP_BRIDGE_SCOPE: &str = "EAGENT_APP_BRIDGE_SCOPE";
const APP_BRIDGE_TARGETS: &str = "EAGENT_APP_BRIDGE_TARGETS";
const MODEL_ALIASES_FILE: &str = "EAGENT_MODEL_ALIASES_FILE";

#[derive(Clone)]
pub struct PiAppBridge {
    url: String,
    token: String,
    shared_parent: bool,
    bot_tool: Option<String>,
    targets: Vec<&'static str>,
}

impl PiAppBridge {
    pub fn with_targets(
        url: String,
        token: String,
        shared_parent: bool,
        targets: Vec<&'static str>,
    ) -> Self {
        Self {
            url,
            token,
            shared_parent,
            bot_tool: None,
            targets,
        }
    }

    pub fn with_bot_tool(mut self, tool: Option<String>) -> Self {
        self.bot_tool = tool;
        self
    }
}

impl std::fmt::Debug for PiAppBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PiAppBridge { .. }")
    }
}

#[derive(Debug, Clone)]
pub struct PiLaunchOptions {
    pub execution: ExecutionBoundary,
    pub cwd: PathBuf,
    pub session: Option<String>,
    pub session_dir: Option<PathBuf>,
    pub initial_route: Option<e_runtime::agent::ModelSelection>,
    pub trust: ProjectTrust,
    pub executable: String,
    /// Optional executable prefix arguments, primarily for wrappers.
    pub executable_args: Vec<String>,
    /// Explicit Pi extension assets owned by this host process.
    pub extension_paths: Vec<PathBuf>,
    pub model_aliases_file: Option<PathBuf>,
    pub app_bridge: Option<PiAppBridge>,
    pub system_guidance: Vec<String>,
    pub shared_extension_ui: bool,
    pub delegated_child: bool,
}

impl PiLaunchOptions {
    pub fn for_cwd(cwd: impl Into<PathBuf>) -> Self {
        Self {
            execution: ExecutionBoundary::Native,
            cwd: cwd.into(),
            session: None,
            session_dir: None,
            initial_route: None,
            trust: ProjectTrust::Native,
            executable: std::env::var("EAGENT_PI_EXECUTABLE").unwrap_or_else(|_| "pi".into()),
            executable_args: Vec::new(),
            extension_paths: Vec::new(),
            model_aliases_file: None,
            app_bridge: None,
            system_guidance: Vec::new(),
            shared_extension_ui: false,
            delegated_child: false,
        }
    }

    pub fn locate_executable(&self) -> Option<PathBuf> {
        #[cfg(windows)]
        return resolve_windows_executable(&self.executable, &e_runtime::platform::search_path());
        #[cfg(not(windows))]
        e_runtime::platform::find_executable(&self.executable)
    }

    pub(super) fn validate_execution(&self) -> Result<(), RuntimeError> {
        if self.execution.enforcement(BackendId::Pi).is_none() {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Unsupported,
                "Pi cannot enforce workspace write",
            ));
        }
        if self.execution == ExecutionBoundary::ReadOnly
            && (self.session.is_some()
                || self.executable_args.iter().any(|arg| arg.starts_with('-'))
                || !self.extension_paths.is_empty()
                || self.app_bridge.is_some()
                || self.model_aliases_file.is_some()
                || !self.system_guidance.is_empty()
                || self.initial_route.as_ref().is_some_and(|route| {
                    [&route.provider, &route.model]
                        .into_iter()
                        .chain(route.reasoning_effort.iter())
                        .any(|arg| arg.starts_with('-'))
                }))
        {
            return Err(RuntimeError::new(
                RuntimeErrorKind::Rejected,
                "Read-only Pi requires a fresh session, a valid route and no host resources",
            ));
        }
        Ok(())
    }

    pub fn args(&self, system_prompt_file: Option<&Path>) -> Vec<String> {
        let mut args = vec!["--mode".into(), "rpc".into()];
        if self.execution != ExecutionBoundary::Native {
            args.extend(
                [
                    "--no-approve",
                    "--no-extensions",
                    "--no-mcp",
                    "--no-prompt-templates",
                    "--no-themes",
                    "--no-skills",
                    "--no-context-files",
                    "--offline",
                    "--tools",
                    "read,grep,find,ls",
                ]
                .map(String::from),
            );
        } else {
            match self.trust {
                ProjectTrust::Native => {}
                ProjectTrust::Approve => args.push("--approve".into()),
                ProjectTrust::Reject => args.push("--no-approve".into()),
            }
        }
        if self.delegated_child || self.execution != ExecutionBoundary::Native {
            args.push("--no-session".into());
        } else {
            if let Some(dir) = &self.session_dir {
                args.extend(["--session-dir".into(), dir.to_string_lossy().into_owned()]);
            }
            if let Some(session) = &self.session {
                args.extend(["--session".into(), session.clone()]);
            }
        }
        if let Some(route) = &self.initial_route {
            args.extend([
                "--provider".into(),
                route.provider.clone(),
                "--model".into(),
                route.model.clone(),
            ]);
            if let Some(effort) = &route.reasoning_effort {
                args.extend(["--thinking".into(), effort.clone()]);
            }
        }
        if self.execution != ExecutionBoundary::Native {
            return args;
        }
        for extension in &self.extension_paths {
            args.extend([
                "--extension".into(),
                extension.to_string_lossy().into_owned(),
            ]);
        }
        if let Some(path) = system_prompt_file {
            args.extend([
                "--append-system-prompt".into(),
                path.to_string_lossy().into_owned(),
            ]);
        }
        args
    }
}

pub(crate) async fn launch_command(
    options: &PiLaunchOptions,
) -> anyhow::Result<(tokio::process::Command, Option<tempfile::TempDir>)> {
    options.validate_execution()?;
    let guidance = if options.system_guidance.is_empty() {
        None
    } else {
        let text = options.system_guidance.join("\n\n");
        Some(tokio::task::spawn_blocking(move || materialize_guidance(&text)).await??)
    };
    let args = options.args(guidance.as_ref().map(|(_, path)| path.as_path()));
    let guidance_dir = guidance.map(|(dir, _)| dir);
    let executable = options.locate_executable().ok_or_else(|| {
        anyhow::anyhow!(
            "Pi executable not found; install Pi or configure --pi or EAGENT_PI_EXECUTABLE"
        )
    })?;
    let mut command = e_runtime::background_process::async_command(&executable);
    e_agent_adapter::process::detach_pane_context(&mut command);
    command
        .args(&options.executable_args)
        .args(args)
        .current_dir(&options.cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    if let Some(extension) = (options.execution == ExecutionBoundary::Native)
        .then(|| e_agent_adapter::acceptance::pi_mcp_extension(&options.cwd))
        .flatten()
    {
        // Explicit host extensions (including the permission hook) remain loaded.
        command
            .args(["--no-extensions", "--extension"])
            .arg(extension);
    }
    command
        .env_remove(APP_BRIDGE_URL)
        .env_remove(APP_BRIDGE_TOKEN)
        .env_remove(APP_BRIDGE_SCOPE)
        .env_remove(APP_BRIDGE_BOT)
        .env_remove(APP_BRIDGE_TARGETS)
        .env_remove(MODEL_ALIASES_FILE)
        // Stale parent environments must not pass retired bridge credentials to tools.
        .env_remove("PIE_APP_BRIDGE_URL")
        .env_remove("PIE_APP_BRIDGE_TOKEN")
        .env_remove("PIE_MODEL_ALIASES_FILE");
    if let Some(bridge) = &options.app_bridge {
        command
            .env(APP_BRIDGE_URL, &bridge.url)
            .env(APP_BRIDGE_TOKEN, &bridge.token)
            .env(APP_BRIDGE_TARGETS, serde_json::to_string(&bridge.targets)?);
        if bridge.shared_parent {
            command.env(APP_BRIDGE_SCOPE, "shared-parent");
            if let Some(tool) = &bridge.bot_tool {
                command.env(APP_BRIDGE_BOT, tool);
            }
        }
    }
    if let Some(path) = &options.model_aliases_file {
        command.env(MODEL_ALIASES_FILE, path);
    }
    Ok((command, guidance_dir))
}

fn materialize_guidance(text: &str) -> std::io::Result<(tempfile::TempDir, PathBuf)> {
    use std::io::Write;

    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.prefix("e-agent-pi-").tempdir()?;
    let path = dir.path().join("e-agent-orchestration.md");
    let mut file = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        file.mode(0o600);
    }
    file.write(true)
        .create_new(true)
        .open(&path)?
        .write_all(text.as_bytes())?;
    Ok((dir, path))
}

#[cfg(windows)]
fn resolve_windows_executable(executable: &str, path_value: &std::ffi::OsStr) -> Option<PathBuf> {
    let requested = Path::new(executable);
    if requested.is_absolute() {
        return executable_candidates(requested)
            .into_iter()
            .find(|candidate| candidate.is_file());
    }

    if requested.file_name()? != requested.as_os_str() {
        return None;
    }
    std::env::split_paths(path_value)
        .filter(|dir| dir.is_absolute())
        .find_map(|directory| {
            executable_candidates(&directory.join(requested))
                .into_iter()
                .find(|candidate| candidate.is_file())
        })
}

#[cfg(windows)]
fn executable_candidates(path: &Path) -> Vec<PathBuf> {
    if path.extension().is_some() {
        return vec![path.to_path_buf()];
    }
    // Prefer native binaries and Windows launchers over npm's extensionless
    // POSIX shim, which CreateProcess cannot execute directly.
    ["exe", "com", "cmd", "bat"]
        .into_iter()
        .map(|extension| path.with_extension(extension))
        .chain(std::iter::once(path.to_path_buf()))
        .collect()
}

pub fn session_arg_is_path(value: &str) -> bool {
    Path::new(value)
        .extension()
        .is_some_and(|ext| ext == "jsonl")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_arguments_preserve_native_trust_default() {
        let mut options = PiLaunchOptions::for_cwd(".");
        assert_eq!(options.args(None), ["--mode", "rpc"]);
        options.trust = ProjectTrust::Approve;
        options.session = Some("s.jsonl".into());
        assert_eq!(
            options.args(None),
            ["--mode", "rpc", "--approve", "--session", "s.jsonl"]
        );
    }

    #[cfg(windows)]
    #[test]
    fn resolves_npm_cmd_shim_from_windows_path() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("pi"), "#!/bin/sh\n").unwrap();
        let shim = temp.path().join("pi.cmd");
        std::fs::write(&shim, "@echo off\r\n").unwrap();
        let path = std::env::join_paths([temp.path()]).unwrap();

        assert_eq!(resolve_windows_executable("pi", &path), Some(shim));
    }
}
