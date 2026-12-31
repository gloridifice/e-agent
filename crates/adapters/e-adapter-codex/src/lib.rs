//! Native adapter for the official Codex app-server stdio transport.

mod permission;
pub const PERMISSION_HANDLER: &dyn e_agent_adapter::permission::Handler = &permission::Handler;

mod catalog;
pub use catalog::usage;
mod command;
mod continuation;
pub use continuation::MAX_HISTORY as MAX_CONTINUATION_CONTEXT_BYTES;
mod history;
mod interaction;
mod mcp;
mod policy;
pub use policy::CodexPermissions;
mod process;
mod profile;
pub use profile::CodexProfile;
mod protocol;
mod wire;
pub use wire::MAX_OUTBOUND_FRAME as MAX_CONTEXT_FRAME;
mod worker;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use e_runtime::{
    agent::ModelProvider, BackendId, LaunchRequest, RuntimeError, RuntimeErrorKind, RuntimeHandle,
};

async fn same_workspace(requested: &Path, reported: &Path) -> bool {
    if requested.is_absolute() && requested == reported {
        return true;
    }
    let requested = requested.to_owned();
    let reported = reported.to_owned();
    tokio::task::spawn_blocking(move || {
        e_agent_adapter::path::same_workspace(&requested, &reported)
    })
    .await
    .unwrap_or(false)
}

/// Spawns one native Codex app-server per runtime binding.
#[derive(Clone, Default)]
pub struct CodexFactory {
    executable: Option<PathBuf>,
    command_approvals: bool,
    shared_steering: bool,
    delegated_child: bool,
    profile: Option<CodexProfile>,
    shared_context: Option<SharedContext>,
}

#[derive(Clone)]
struct SharedContext {
    scope: [u8; 32],
    expected: Option<[u8; 32]>,
    commit: Option<ContinuationCheck>,
}

/// A private readiness-to-commit readback, never a native input.
#[derive(Clone, Default)]
pub struct ContinuationCheck(Arc<continuation::CommitCheck>);

impl ContinuationCheck {
    pub async fn recheck(&self) -> Result<Option<usize>, RuntimeError> {
        self.0.recheck().await
    }
}

impl CodexFactory {
    pub fn locate_executable() -> Option<PathBuf> {
        process::discover()
    }

    /// Use an explicit absolute path to a native Codex executable (not a shell wrapper on Windows).
    pub fn new(executable: PathBuf) -> Self {
        Self {
            executable: Some(executable),
            ..Self::default()
        }
    }

    /// Await on a Tokio runtime with the absolute workspace path, before opening a binding.
    /// Uses only app-server initialization and provider/model lists. The probe owns
    /// its process; cancelling the future drops it. An empty list or `Unsupported`
    /// means the app-server was reachable but had no standalone catalog to offer.
    /// Keep the returned provider/model IDs unchanged in `LaunchRequest::initial_route`.
    /// Use an advertised effort ID, or leave it unset for the native default.
    pub async fn discover_models(&self, cwd: &Path) -> Result<Vec<ModelProvider>, RuntimeError> {
        let executable = self.probe_executable(cwd).await?;
        catalog::discover(&executable, cwd).await
    }

    async fn probe_executable(&self, cwd: &Path) -> Result<PathBuf, RuntimeError> {
        self.validate_paths(cwd)?;
        match self.executable.clone() {
            Some(executable) => Some(executable),
            None => tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tokio::task::spawn_blocking(process::discover),
            )
            .await
            .map_err(|_| protocol::fault("Codex executable lookup timed out"))?
            .map_err(|_| protocol::fault("Codex executable lookup did not finish"))?,
        }
        .ok_or_else(|| {
            RuntimeError::new(
                RuntimeErrorKind::Transport,
                "Native Codex CLI was not located",
            )
        })
    }

    /// Enable scoped approval review for clients that display all fields,
    /// obtain explicit consent, and handle withdrawal.
    pub fn with_approval_review(mut self) -> Self {
        self.command_approvals = true;
        self
    }

    pub fn with_shared_steering(mut self) -> Self {
        self.shared_steering = true;
        self
    }

    /// Qualify a managed shared parent; no other dispatch path reads or learns seals.
    pub fn with_shared_context(
        mut self,
        scope: [u8; 32],
        expected: Option<[u8; 32]>,
        commit: Option<ContinuationCheck>,
    ) -> Self {
        self.shared_context = Some(SharedContext {
            scope,
            expected,
            commit,
        });
        self
    }

    pub fn with_profile(mut self, profile: CodexProfile) -> Self {
        self.profile = Some(profile);
        self
    }

    pub fn for_delegated_child(mut self) -> Self {
        self.delegated_child = true;
        self
    }

    fn validate_paths(&self, cwd: &Path) -> Result<(), RuntimeError> {
        use RuntimeErrorKind::Rejected;
        if !cwd.is_absolute()
            || self
                .executable
                .as_ref()
                .is_some_and(|path| !path.is_absolute())
        {
            return Err(RuntimeError::new(
                Rejected,
                "Codex requires an absolute workspace and executable path",
            ));
        }
        #[cfg(windows)]
        if self.executable.as_ref().is_some_and(|path| {
            !path
                .extension()
                .and_then(|v| v.to_str())
                .is_some_and(|v| v.eq_ignore_ascii_case("exe"))
        }) {
            return Err(RuntimeError::new(
                Rejected,
                "Codex requires a native .exe on Windows",
            ));
        }
        Ok(())
    }

    pub fn open_dispatch(&self, launch: LaunchRequest) -> Result<RuntimeHandle, RuntimeError> {
        self.validate_launch(&launch)?;
        worker::dispatch::spawn(self.clone(), launch, None)
    }

    /// Managed endpoint. Supply `NativeDefault` in the launch request and
    /// an I/O-free effective-level source here, never the ordered resolver.
    pub fn open_dispatch_managed(
        &self,
        launch: LaunchRequest,
        permissions: CodexPermissions,
    ) -> Result<RuntimeHandle, RuntimeError> {
        self.validate_launch(&launch)?;
        worker::dispatch::spawn(self.clone(), launch, Some(permissions))
    }

    fn validate_launch(&self, launch: &LaunchRequest) -> Result<(), RuntimeError> {
        use RuntimeErrorKind::{Rejected, Unsupported};
        self.validate_paths(&launch.cwd)?;
        if self.profile.is_some() && launch.initial_route.is_some() {
            return Err(RuntimeError::new(
                Rejected,
                "Specify a Codex profile or an explicit route, not both",
            ));
        }
        if launch.continuation.as_ref().is_some_and(|reference| {
            reference.backend != BackendId::Codex
                || reference.resume_ref != reference.source_id
                || !protocol::valid_id(&reference.resume_ref)
        }) {
            return Err(RuntimeError::new(Rejected, "Invalid Codex continuation"));
        }
        if launch.initial_route.as_ref().is_some_and(|route| {
            !protocol::valid_id(&route.provider)
                || !protocol::valid_id(&route.model)
                || route
                    .reasoning_effort
                    .as_deref()
                    .is_some_and(|effort| !protocol::valid_id(effort))
        }) {
            return Err(RuntimeError::new(Rejected, "Invalid initial Codex route"));
        }
        if self.shared_context.as_ref().is_some_and(|context| {
            context.expected.is_some() != launch.continuation.is_some()
                || context.expected.is_some() != context.commit.is_some()
                || launch.execution != e_runtime::ExecutionBoundary::Native
                || launch.host_mcp.is_none()
                || !self.shared_steering
                || self.profile.is_some()
                || self.delegated_child
        }) {
            return Err(RuntimeError::new(
                Rejected,
                "Invalid Codex shared continuation scope",
            ));
        }
        policy::validate(launch)?;
        if launch
            .system_guidance
            .iter()
            .any(|section| section.len() > e_runtime::delegation_guidance::MAX_SECTION_BYTES)
        {
            return Err(RuntimeError::new(
                Rejected,
                "Codex guidance section exceeds 4,000 UTF-8 bytes",
            ));
        }
        if !launch.host_tools.is_empty() {
            return Err(RuntimeError::new(
                Unsupported,
                "Codex host tool registration is not qualified",
            ));
        }
        Ok(())
    }
}
