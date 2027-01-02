use std::path::PathBuf;

use anyhow::bail;
use e_runtime::{BackendId, Binding, LaunchPolicy, LaunchRequest, RuntimeHandle};

use crate::backends::{antigravity::AntigravityFactory, codex::CodexFactory, dsh, omp};

#[derive(Clone)]
pub struct NativeLaunch {
    pub backend: BackendId,
    pub cwd: PathBuf,
    pub(crate) execution: e_runtime::ExecutionBoundary,
    pub(crate) delegated_child: bool,
    pub(crate) codex_profile: Option<crate::backends::codex::CodexProfile>,
    pub(crate) codex_policy: Option<crate::backends::codex::CodexPermissions>,
    executable: Option<PathBuf>,
    pub(crate) guidance: Option<crate::backends::Guidance>,
}

impl NativeLaunch {
    pub fn defaults(backend: BackendId, cwd: PathBuf) -> Self {
        Self {
            backend,
            cwd,
            execution: e_runtime::ExecutionBoundary::Native,
            delegated_child: false,
            codex_profile: None,
            codex_policy: None,
            guidance: None,
            executable: match backend {
                BackendId::Codex => std::env::var_os("EAGENT_CODEX_EXECUTABLE").map(PathBuf::from),
                BackendId::Antigravity => {
                    std::env::var_os("EAGENT_ANTIGRAVITY_EXECUTABLE").map(PathBuf::from)
                }
                BackendId::Dsh => dsh::configured_executable(),
                BackendId::Omp => omp::configured_executable(),
                _ => None,
            },
        }
    }

    pub fn with_executable(mut self, executable: Option<PathBuf>) -> Self {
        self.executable = executable;
        self
    }

    pub fn locate_executable(&self) -> Option<PathBuf> {
        if self.backend == BackendId::Dsh {
            return dsh::locate_executable(self.executable.clone());
        }
        if self.backend == BackendId::Omp {
            return omp::locate_executable(self.executable.clone());
        }
        if self.backend == BackendId::Pi {
            return self
                .executable
                .clone()
                .filter(|path| e_runtime::platform::is_executable(path));
        }
        if let Some(path) = &self.executable {
            return (e_runtime::platform::is_executable(path)
                && (!cfg!(windows)
                    || path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))))
            .then(|| path.clone());
        }
        match self.backend {
            BackendId::Codex => CodexFactory::locate_executable(),
            BackendId::Antigravity => AntigravityFactory::locate_executable(),
            _ => None,
        }
    }

    pub async fn discover_models(
        self,
    ) -> Result<Vec<e_runtime::agent::ModelProvider>, e_runtime::RuntimeError> {
        match self.backend {
            BackendId::Codex => {
                self.executable
                    .map(CodexFactory::new)
                    .unwrap_or_default()
                    .discover_models(&self.cwd)
                    .await
            }
            BackendId::Antigravity => {
                match self.executable {
                    Some(path) => AntigravityFactory::with_executable(path)?,
                    None => AntigravityFactory::new(),
                }
                .discover_models(&self.cwd)
                .await
            }
            BackendId::Dsh => dsh::discover_models(&self.cwd, self.executable).await,
            BackendId::Omp => omp::discover_models(&self.cwd, self.executable).await,
            _ => Err(e_runtime::RuntimeError::new(
                e_runtime::RuntimeErrorKind::Rejected,
                "Unsupported native discovery target",
            )),
        }
    }

    pub(crate) fn antigravity_factory(
        executable: Option<PathBuf>,
        guidance: Option<crate::backends::Guidance>,
        mcp: Option<&e_runtime::HostMcpServer>,
    ) -> anyhow::Result<AntigravityFactory> {
        let factory = match executable {
            Some(path) => AntigravityFactory::with_executable(path)?,
            None => AntigravityFactory::new(),
        }
        .with_permission_review()
        .with_guidance(guidance);
        Ok(if let Some(mcp) = mcp {
            factory.with_managed_mcp_stdio(&mcp.name, super::mcp_stdio::helper(mcp)?)
        } else {
            factory.with_managed_authentication()
        })
    }

    pub fn open(
        self,
        binding: Binding,
        continuation: Option<e_runtime::NativeContinuation>,
        initial_route: Option<e_runtime::agent::ModelSelection>,
        policy: LaunchPolicy,
        host_mcp: Option<e_runtime::HostMcpServer>,
        system_guidance: Vec<String>,
    ) -> anyhow::Result<RuntimeHandle> {
        if self
            .executable
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        {
            bail!(
                "Configure an absolute executable path for {}",
                self.backend.name()
            );
        }
        if self.backend == BackendId::Dsh {
            anyhow::ensure!(
                continuation.is_none() && self.execution == e_runtime::ExecutionBoundary::Native,
                "DSH requires a fresh ACP session with its native execution boundary"
            );
            return Ok(dsh::open_dispatch(
                binding,
                self.cwd,
                self.executable,
                initial_route,
                host_mcp,
                None,
            )?);
        }
        if self.backend == BackendId::Omp {
            anyhow::ensure!(
                continuation.is_none() && self.execution == e_runtime::ExecutionBoundary::Native,
                "OMP requires a fresh ACP session with its native execution boundary"
            );
            return Ok(omp::open_dispatch(
                binding,
                self.cwd,
                self.executable,
                initial_route,
                host_mcp,
                None,
            )?);
        }
        if self.backend == BackendId::Cursor {
            let (worker, _) = crate::backends::cursor::open_dispatch(
                self.executable,
                LaunchRequest {
                    binding,
                    cwd: self.cwd,
                    continuation,
                    initial_route,
                    policy,
                    execution: self.execution,
                    host_tools: Vec::new(),
                    host_mcp,
                    system_guidance,
                },
            )?;
            return Ok(worker);
        }
        let launch = LaunchRequest {
            binding,
            cwd: self.cwd,
            continuation,
            initial_route,
            policy,
            execution: self.execution,
            host_tools: Vec::new(),
            host_mcp,
            system_guidance,
        };
        Ok(match (self.backend, self.executable) {
            (BackendId::Claude, executable) => {
                crate::backends::claude::ClaudeFactory { executable }.open_dispatch(launch)?
            }
            (BackendId::Codex, executable) => {
                let factory = executable
                    .map(CodexFactory::new)
                    .unwrap_or_default()
                    .with_approval_review();
                let factory = if self.delegated_child {
                    factory.for_delegated_child()
                } else {
                    factory
                };
                let factory = match self.codex_profile {
                    Some(profile) => factory.with_profile(profile),
                    None => factory,
                };
                match self.codex_policy {
                    Some(policy) => factory.open_dispatch_managed(launch, policy)?,
                    None => factory.open_dispatch(launch)?,
                }
            }
            (BackendId::Antigravity, executable) => {
                Self::antigravity_factory(executable, self.guidance, launch.host_mcp.as_ref())?
                    .open_dispatch(launch)?
            }
            _ => bail!("use the backend's native application runner"),
        })
    }
}
