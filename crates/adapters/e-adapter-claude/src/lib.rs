use std::{path::PathBuf, time::Duration};

use e_runtime::{
    agent::ModelSelection, spawn_dispatch_runtime, spawn_runtime, BackendId, LaunchPolicy,
    LaunchRequest, RuntimeError, RuntimeErrorKind, RuntimeFactory, RuntimeHandle,
};

mod permission;
pub const PERMISSION_HANDLER: &dyn e_agent_adapter::permission::Handler = &permission::Handler;

mod models;
mod session;
mod tools;
mod transport;

pub use session::{discover_models, usage};
pub use transport::MAX_FRAME as MAX_CONTEXT_FRAME;

const QUALIFIED_VERSIONS: &[&str] = &["2.1.185", "2.1.197", "2.1.330", "2.1.354"];

fn has_sdk_catalog(version: &str) -> bool {
    matches!(version, "2.1.330" | "2.1.354")
}
const PROVIDER: &str = "claude";
const CONTROL_LIMIT: Duration = Duration::from_secs(8);

fn allowed_tools(execution: e_runtime::ExecutionBoundary) -> &'static str {
    if execution == e_runtime::ExecutionBoundary::Native {
        "default"
    } else {
        "Read,Glob,Grep"
    }
}

pub struct ClaudeFactory {
    pub executable: Option<PathBuf>,
}

impl RuntimeFactory for ClaudeFactory {
    fn backend(&self) -> BackendId {
        BackendId::Claude
    }

    fn open(&self, launch: LaunchRequest) -> Result<RuntimeHandle, RuntimeError> {
        self.open_with_parent::<()>(launch, None)
    }
}

type StdioHelper =
    fn(&e_runtime::HostMcpServer) -> std::io::Result<e_agent_adapter::mcp::StdioHelper>;
type Parent<T> = (e_agent_adapter::mcp::ParentMcp<T>, StdioHelper);

impl ClaudeFactory {
    pub fn open_with_parent<T: Send + Sync + 'static>(
        &self,
        launch: LaunchRequest,
        parent: Option<Parent<T>>,
    ) -> Result<RuntimeHandle, RuntimeError> {
        self.open_binding(launch, parent, false)
    }

    /// Stage 3 entry point. The receiver must reduce complete operation batches.
    pub fn open_dispatch(&self, launch: LaunchRequest) -> Result<RuntimeHandle, RuntimeError> {
        self.open_dispatch_with_parent::<()>(launch, None)
    }

    pub fn open_dispatch_with_parent<T: Send + Sync + 'static>(
        &self,
        launch: LaunchRequest,
        parent: Option<Parent<T>>,
    ) -> Result<RuntimeHandle, RuntimeError> {
        self.open_binding(launch, parent, true)
    }

    fn open_binding<T: Send + Sync + 'static>(
        &self,
        mut launch: LaunchRequest,
        parent: Option<Parent<T>>,
        dispatch: bool,
    ) -> Result<RuntimeHandle, RuntimeError> {
        if launch.execution.enforcement(self.backend()).is_none()
            || (launch.execution == e_runtime::ExecutionBoundary::Native
                && !matches!(launch.policy, LaunchPolicy::NativeDefault))
            || launch.continuation.is_some()
            || launch.host_mcp.is_some()
            || (parent.is_some() && launch.execution != e_runtime::ExecutionBoundary::Native)
            || !launch.host_tools.is_empty()
        {
            return Err(error(
                RuntimeErrorKind::Unsupported,
                "Claude Code requires a fresh native or read-only launch without host tools",
            ));
        }
        if launch
            .initial_route
            .as_ref()
            .is_some_and(|route| !valid_route(route))
        {
            return Err(route_error());
        }
        launch.cwd = launch.cwd.canonicalize().map_err(|_| {
            error(
                RuntimeErrorKind::Rejected,
                "Cannot verify the Claude Code workspace",
            )
        })?;
        let explicit = executable(self.executable.clone())?;
        if dispatch {
            let table = session::live::manifest()?;
            Ok(spawn_dispatch_runtime(launch.binding, |endpoint| {
                session::run(
                    session::Endpoint::Dispatch(endpoint, table),
                    launch,
                    explicit,
                    parent,
                )
            }))
        } else {
            Ok(spawn_runtime(launch.binding, |endpoint| {
                session::run(
                    session::Endpoint::Legacy(endpoint),
                    launch,
                    explicit,
                    parent,
                )
            }))
        }
    }
}

pub fn cli_available() -> bool {
    executable(None).and_then(transport::locate).is_ok()
}

fn executable(path: Option<PathBuf>) -> Result<Option<PathBuf>, RuntimeError> {
    let explicit = path.or_else(|| std::env::var_os("EAGENT_CLAUDE_EXECUTABLE").map(PathBuf::from));
    if explicit.as_ref().is_some_and(|path| {
        !path.is_absolute()
            || (cfg!(windows)
                && !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
    }) {
        return Err(error(
            RuntimeErrorKind::Rejected,
            "Claude Code executable must be an absolute native executable path (.exe on Windows)",
        ));
    }
    Ok(explicit)
}

fn error(kind: RuntimeErrorKind, message: &'static str) -> RuntimeError {
    RuntimeError::new(kind, message)
}

fn invalid() -> RuntimeError {
    error(
        RuntimeErrorKind::Transport,
        "Claude Code returned an unexpected streaming message; native work was not retried",
    )
}

fn route_error() -> RuntimeError {
    error(
        RuntimeErrorKind::Rejected,
        "Claude Code did not confirm the exact model and effort; choose the native default or a supported Claude Code route",
    )
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'-' | b'_' | b'.' | b':' | b'/' | b'@' | b'[' | b']' | b'+'
                )
        })
}

fn ordinary_text(text: &str) -> bool {
    let text = text.trim_start();
    !text.is_empty() && !text.starts_with(['/', '!'])
}

fn valid_route(route: &ModelSelection) -> bool {
    route.provider == PROVIDER
        && valid_id(&route.model)
        && route
            .reasoning_effort
            .as_deref()
            .is_none_or(models::valid_effort)
}

fn request_id() -> Result<String, RuntimeError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| {
        error(
            RuntimeErrorKind::Transport,
            "Cannot allocate Claude Code identities",
        )
    })?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut id = String::with_capacity(36);
    for (i, byte) in bytes.into_iter().enumerate() {
        use std::fmt::Write;
        if matches!(i, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        let _ = write!(id, "{byte:02x}");
    }
    Ok(id)
}
