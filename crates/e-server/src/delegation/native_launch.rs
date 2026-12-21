use std::path::PathBuf;

use anyhow::bail;
use e_runtime::{BackendId, Binding, LaunchPolicy, LaunchRequest, RuntimeHandle};

use crate::backends::{antigravity::AntigravityFactory, codex::CodexFactory, dsh::acp};

#[derive(Clone)]
pub struct NativeLaunch {
    pub backend: BackendId,
    pub cwd: PathBuf,
    pub(crate) execution: e_runtime::ExecutionBoundary,
    executable: Option<PathBuf>,
    pub(crate) prompts: Option<crate::prompts::Inputs>,
}

impl NativeLaunch {
    pub fn defaults(backend: BackendId, cwd: PathBuf) -> Self {
        Self {
            backend,
            cwd,
            execution: e_runtime::ExecutionBoundary::Native,
            prompts: None,
            executable: match backend {
                BackendId::Codex => std::env::var_os("EAGENT_CODEX_EXECUTABLE").map(PathBuf::from),
                BackendId::Antigravity => {
                    std::env::var_os("EAGENT_ANTIGRAVITY_EXECUTABLE").map(PathBuf::from)
                }
                BackendId::Dsh => acp::configured_executable(),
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
            return acp::locate_executable(self.executable.clone());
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
            BackendId::Dsh => {
                crate::backends::dsh::discovery::discover_models(&self.cwd, self.executable).await
            }
            _ => Err(e_runtime::RuntimeError::new(
                e_runtime::RuntimeErrorKind::Rejected,
                "Unsupported native discovery target",
            )),
        }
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
            return Ok(acp::open(
                binding,
                self.cwd,
                self.executable,
                initial_route,
                host_mcp,
                None,
            ));
        }
        if self.backend == BackendId::Cursor {
            let (worker, _) = crate::backends::cursor::open(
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
        let factory: Box<dyn e_runtime::RuntimeFactory> = match (self.backend, self.executable) {
            (BackendId::Claude, executable) => {
                Box::new(crate::backends::claude::ClaudeFactory { executable })
            }
            (BackendId::Codex, Some(path)) => {
                Box::new(CodexFactory::new(path).with_approval_review())
            }
            (BackendId::Codex, None) => Box::new(CodexFactory::default().with_approval_review()),
            (BackendId::Antigravity, executable) => {
                let mut factory = match executable {
                    Some(path) => AntigravityFactory::with_executable(path)?,
                    None => AntigravityFactory::new(),
                }
                .with_permission_review();
                factory.prompts = self
                    .prompts
                    .map(|inputs| inputs.for_backend(BackendId::Antigravity));
                if let Some(mcp) = &host_mcp {
                    factory = factory.with_managed_mcp_stdio(super::mcp_stdio::descriptor(mcp)?);
                } else {
                    factory = factory.with_managed_authentication();
                }
                Box::new(factory)
            }
            _ => bail!("use the backend's native application runner"),
        };
        Ok(factory.open(LaunchRequest {
            binding,
            cwd: self.cwd,
            continuation,
            initial_route,
            policy,
            execution: self.execution,
            host_tools: Vec::new(),
            host_mcp,
            system_guidance,
        })?)
    }
}
