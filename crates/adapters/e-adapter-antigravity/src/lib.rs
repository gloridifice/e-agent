//! Native adapter for the user-installed Antigravity CLI (`agy acp`).

mod permission;
pub const PERMISSION_HANDLER: &dyn e_agent_adapter::permission::Handler = &permission::Handler;

mod catalog;
mod session;
pub use session::MAX_TEXT as MAX_PROMPT_TEXT;
mod transport;
mod wire;

use std::path::{Path, PathBuf};

use e_runtime::{
    agent::ModelProvider, BackendId, LaunchRequest, ParentContinuity, RuntimeError,
    RuntimeErrorKind, RuntimeHandle,
};

use self::catalog::PROVIDER;

#[derive(Default)]
pub struct AntigravityFactory {
    executable: Option<PathBuf>,
    permission_review: bool,
    managed_mcp_stdio: Option<serde_json::Value>,
    authenticate_managed: bool,
    prompts: Option<e_agent_adapter::mcp::Guidance>,
}

impl AntigravityFactory {
    pub fn locate_executable() -> Option<std::path::PathBuf> {
        transport::discover()
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Select an existing native executable without changing PATH or native settings.
    pub fn with_executable(executable: impl AsRef<Path>) -> Result<Self, RuntimeError> {
        let executable = executable.as_ref();
        if !executable.is_absolute() {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "agy executable path must be absolute",
            ));
        }
        #[cfg(windows)]
        if !executable
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Use the native agy.exe, not a shell launcher",
            ));
        }
        Ok(Self {
            executable: Some(executable.to_owned()),
            ..Self::default()
        })
    }

    /// Await on a Tokio runtime with the absolute workspace path, before opening a binding.
    /// Runs only `agy models`, not ACP or a session. The probe owns its process;
    /// cancelling the future drops it. An empty list means the CLI gave no models.
    /// Keep the single provider ID and exact model ID in `LaunchRequest::initial_route`;
    /// suffixes are part of the model ID, not separate effort settings. At launch,
    /// an explicit effort requires a matching option reported by the ACP session.
    pub async fn discover_models(&self, cwd: &Path) -> Result<Vec<ModelProvider>, RuntimeError> {
        let executable = self.probe_executable(cwd).await?;
        catalog::from_tsv(&transport::query(&executable, cwd, &["models"]).await?)
    }

    async fn probe_executable(&self, cwd: &Path) -> Result<std::path::PathBuf, RuntimeError> {
        validate_workspace(cwd)?;
        match self.executable.clone() {
            Some(executable) => Some(executable),
            None => tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tokio::task::spawn_blocking(transport::discover),
            )
            .await
            .map_err(|_| {
                error(
                    RuntimeErrorKind::Transport,
                    "agy executable lookup timed out",
                )
            })?
            .map_err(|_| {
                error(
                    RuntimeErrorKind::Transport,
                    "agy executable lookup did not finish",
                )
            })?,
        }
        .ok_or_else(|| {
            error(
                RuntimeErrorKind::Transport,
                "Native agy executable was not located",
            )
        })
    }

    /// Opt in only for clients that show complete approval details, obtain
    /// explicit one-time consent, and clear retired decisions.
    pub fn with_permission_review(mut self) -> Self {
        self.permission_review = true;
        self
    }

    pub fn with_guidance(mut self, prompts: Option<e_agent_adapter::mcp::Guidance>) -> Self {
        self.prompts = prompts;
        self
    }

    pub fn with_managed_mcp_stdio(
        mut self,
        name: &str,
        helper: e_agent_adapter::mcp::StdioHelper,
    ) -> Self {
        self.managed_mcp_stdio = Some(e_agent_acp::stdio_mcp(name, helper));
        self.with_managed_authentication()
    }

    pub fn with_managed_authentication(mut self) -> Self {
        self.authenticate_managed = true;
        self
    }

    /// Launch for a batch-aware caller that owns keyed decisions. A managed
    /// launch's live permission resolver must be bounded and I/O-free.
    pub fn open_dispatch(&self, launch: LaunchRequest) -> Result<RuntimeHandle, RuntimeError> {
        self.validate_launch(&launch)?;
        session::dispatch::spawn(self, launch, session::Continuity::Standalone)
    }

    /// Open a batch-aware shared worker. Only ordinary saved parents may pass continuity.
    pub fn open_shared_dispatch(
        &self,
        launch: LaunchRequest,
        continuity: Option<ParentContinuity>,
    ) -> Result<RuntimeHandle, RuntimeError> {
        if launch.continuation.is_some() {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Shared Antigravity requires parent continuity instead of a held load",
            ));
        }
        self.validate_launch(&launch)?;
        validate_continuation(
            continuity
                .as_ref()
                .and_then(|scope| scope.resume.as_ref().map(|(target, _)| target)),
        )?;
        session::dispatch::spawn(self, launch, session::Continuity::Shared(continuity))
    }

    fn validate_launch(&self, launch: &LaunchRequest) -> Result<(), RuntimeError> {
        validate_workspace(&launch.cwd)?;
        validate_continuation(launch.continuation.as_ref())?;
        if let Some(route) = &launch.initial_route {
            if route.provider != PROVIDER
                || !wire::valid_id(&route.model)
                || route
                    .reasoning_effort
                    .as_deref()
                    .is_some_and(|id| !wire::valid_id(id))
            {
                return Err(error(
                    RuntimeErrorKind::Rejected,
                    "Invalid Antigravity route",
                ));
            }
        }
        if launch
            .execution
            .enforcement(BackendId::Antigravity)
            .is_none()
        {
            return Err(error(
                RuntimeErrorKind::Unsupported,
                "Antigravity cannot enforce a scoped launch policy",
            ));
        }
        if launch
            .system_guidance
            .iter()
            .any(|section| section.len() > e_runtime::delegation_guidance::MAX_SECTION_BYTES)
        {
            return Err(error(
                RuntimeErrorKind::Rejected,
                "Antigravity guidance section exceeds 4,000 UTF-8 bytes",
            ));
        }
        if !launch.host_tools.is_empty() {
            return Err(error(
                RuntimeErrorKind::Unsupported,
                "Dynamic host tools are not qualified for Antigravity ACP",
            ));
        }
        Ok(())
    }
}

fn validate_continuation(item: Option<&e_runtime::NativeContinuation>) -> Result<(), RuntimeError> {
    if item.is_some_and(|item| {
        item.backend != BackendId::Antigravity
            || item.resume_ref != item.source_id
            || !wire::valid_id(&item.resume_ref)
    }) {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Invalid Antigravity continuation",
        ));
    }
    Ok(())
}

fn error(kind: RuntimeErrorKind, text: impl Into<String>) -> RuntimeError {
    RuntimeError::new(kind, text)
}

pub async fn usage(cwd: &Path) -> Option<Vec<e_agent_adapter::usage::Window>> {
    let exe = AntigravityFactory::new().probe_executable(cwd).await.ok()?;
    let output = transport::query(&exe, cwd, &["usage", "--json"])
        .await
        .ok()?;
    windows(&serde_json::from_slice(&output).ok()?)
}

fn windows(data: &serde_json::Value) -> Option<Vec<e_agent_adapter::usage::Window>> {
    if data["status"] != "SUCCESS" || data["command"]["name"] != "usage" {
        return None;
    }
    let mut windows = Vec::new();
    for group in data.pointer("/command/data/groups")?.as_array()? {
        for b in group["buckets"].as_array()? {
            let minutes = match b["window"].as_str()? {
                "weekly" => 10080,
                "5h" => 300,
                _ => continue,
            };
            windows.extend(e_agent_adapter::usage::Window::new(
                group["name"].as_str()?,
                minutes,
                b["remaining_fraction"].as_f64()? * 100.,
                b["reset_time"].as_str().and_then(|t| t.parse().ok()),
            ));
        }
    }
    Some(windows)
}

#[test]
fn usage_preserves_group_fraction_and_ignores_the_epoch_reset_sentinel() {
    let response = serde_json::json!({"status":"SUCCESS", "command":{"name":"usage", "data":{"groups":[
        {"name":"Gemini", "buckets":[{"window":"weekly", "remaining_fraction":0.9588, "reset_time":"2026-12-23T01:59:29Z"}]},
        {"name":"Other", "buckets":[{"window":"5h", "remaining_fraction":1.0, "reset_time":"1970-01-01T00:00:00Z"}]}
    ]}}});
    let rows = windows(&response).unwrap();
    let actual = rows
        .iter()
        .map(|w| {
            (
                w.group.as_str(),
                w.minutes,
                w.remaining,
                w.resets_at.is_some(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        [("Gemini", 10080, 96, true), ("Other", 300, 100, false)]
    );
}

fn validate_workspace(cwd: &Path) -> Result<(), RuntimeError> {
    if !cwd.is_absolute() || cwd.to_str().is_none() {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Antigravity requires an absolute UTF-8 workspace path",
        ));
    }
    Ok(())
}
