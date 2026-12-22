use std::{future::Future, io, pin::Pin};

use e_runtime::{HostMcpServer, RuntimeError, RuntimeErrorKind};
use tokio::sync::oneshot;

type CandidateFuture<T> = Pin<Box<dyn Future<Output = io::Result<McpCandidate<T>>> + Send>>;
type StartCandidate<T> = dyn Fn() -> CandidateFuture<T> + Send + Sync;

/// Host-side evidence for one binding-owned MCP candidate.
pub trait Endpoint {
    fn host_mcp(&self) -> HostMcpServer;
    fn tool_names(&self) -> Vec<String>;
    fn listed(&self) -> bool;
}

/// A host-owned helper invocation, before translation into a native protocol.
pub struct StdioHelper {
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

// A fresh candidate per native handshake, including a reviewed Cursor restart.
pub struct ParentMcp<T> {
    start: Box<StartCandidate<T>>,
    guidance: Guidance,
    ready: oneshot::Sender<Option<T>>,
}

pub struct McpCandidate<T> {
    owner: T,
    host: fn(&T) -> HostMcpServer,
    tools: fn(&T) -> Vec<String>,
    listed: fn(&T) -> bool,
}

impl<T> McpCandidate<T> {
    fn new(owner: T) -> Self
    where
        T: Endpoint,
    {
        Self {
            owner,
            host: T::host_mcp,
            tools: T::tool_names,
            listed: T::listed,
        }
    }

    pub fn host_mcp(&self) -> HostMcpServer {
        (self.host)(&self.owner)
    }

    pub fn tool_names(&self) -> Vec<String> {
        (self.tools)(&self.owner)
    }

    pub fn listed(&self) -> bool {
        (self.listed)(&self.owner)
    }
}

impl<T> ParentMcp<T> {
    pub fn new<F>(
        guidance: Guidance,
        start: impl Fn() -> F + Send + Sync + 'static,
    ) -> (Self, oneshot::Receiver<Option<T>>)
    where
        T: Endpoint,
        F: Future<Output = io::Result<T>> + Send + 'static,
    {
        let (ready, receiver) = oneshot::channel();
        (
            Self {
                start: Box::new(move || {
                    let start = start();
                    Box::pin(async move { start.await.map(McpCandidate::new) })
                }),
                guidance,
                ready,
            },
            receiver,
        )
    }

    pub async fn candidate(&self) -> Result<McpCandidate<T>, RuntimeError> {
        (self.start)().await.map_err(|_| {
            RuntimeError::new(
                RuntimeErrorKind::Transport,
                "Could not start the application tool bridge",
            )
        })
    }

    pub fn guidance(&self, enabled: bool) -> Result<Vec<String>, RuntimeError> {
        (self.guidance)(enabled).map_err(|msg| RuntimeError::new(RuntimeErrorKind::Rejected, msg))
    }

    pub fn confirm(self, bridge: Option<McpCandidate<T>>) -> Result<(), RuntimeError> {
        self.ready
            .send(bridge.map(|candidate| candidate.owner))
            .map_err(|_| {
                RuntimeError::new(
                    RuntimeErrorKind::Rejected,
                    "Application tool binding retired",
                )
            })
    }
}

// The native handshake determines whether host tools are available.
pub type Guidance = std::sync::Arc<dyn Fn(bool) -> Result<Vec<String>, &'static str> + Send + Sync>;
