use std::{io, path::PathBuf, time::Duration};

use e_runtime::{
    agent::ModelProvider,
    local_catalog::{Reply, Request, Window},
    shared_session::ClientMessage,
    BackendId, RuntimeErrorKind,
};

use super::LocalHost;

fn unexpected() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid local catalog reply")
}

impl LocalHost {
    async fn catalog(&self, request: Request) -> io::Result<Reply> {
        let mut connection = self.endpoint.connect_or_launch().await?;
        tokio::time::timeout(Duration::from_secs(180), async {
            connection
                .send(&ClientMessage::LocalCatalog { request })
                .await?;
            connection.recv().await?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "local service closed the catalog connection",
                )
            })
        })
        .await?
    }

    pub async fn bot(
        &self,
        request: e_runtime::bot::Request,
    ) -> io::Result<e_runtime::bot::Snapshot> {
        match self.catalog(Request::Bot(request)).await? {
            Reply::Bot(result) => result.map_err(io::Error::other),
            _ => Err(unexpected()),
        }
    }

    pub async fn project_memory(
        &self,
        request: e_runtime::project_memory::Request,
    ) -> io::Result<Vec<e_runtime::project_memory::Fact>> {
        match self.catalog(Request::ProjectMemory(request)).await? {
            Reply::ProjectMemory(result) => result.map_err(io::Error::other),
            _ => Err(unexpected()),
        }
    }

    pub async fn project_memory_preference(
        &self,
        request: e_runtime::project_memory::Preference,
    ) -> io::Result<bool> {
        match self
            .catalog(Request::ProjectMemoryPreference(request))
            .await?
        {
            Reply::ProjectMemoryPreference(result) => result.map_err(io::Error::other),
            _ => Err(unexpected()),
        }
    }

    pub async fn bot_prompts(
        &self,
        request: e_runtime::bot::prompts::Request,
    ) -> io::Result<e_runtime::bot::prompts::Page> {
        match self.catalog(Request::BotPrompts(request)).await? {
            Reply::BotPrompts(result) => result.map_err(io::Error::other),
            _ => Err(unexpected()),
        }
    }

    pub async fn installed_agents(&self) -> io::Result<Vec<BackendId>> {
        match self.catalog(Request::Installed).await? {
            Reply::Installed(agents) => Ok(agents),
            _ => Err(unexpected()),
        }
    }

    pub async fn discover_models(
        &self,
        backend: BackendId,
        cwd: PathBuf,
    ) -> Result<Vec<ModelProvider>, RuntimeErrorKind> {
        match self.catalog(Request::Models { backend, cwd }).await {
            Ok(Reply::Models(result)) => result,
            _ => Err(RuntimeErrorKind::Transport),
        }
    }

    pub async fn subscription_usage(
        &self,
        backend: BackendId,
        cwd: PathBuf,
    ) -> Option<Vec<Window>> {
        match self.catalog(Request::Usage { backend, cwd }).await {
            Ok(Reply::Usage(windows)) => windows,
            _ => None,
        }
    }

    pub async fn usage_statistics(
        &self,
        query: e_runtime::usage_stats::Query,
    ) -> io::Result<e_runtime::usage_stats::Page> {
        match self.catalog(Request::UsageStatistics(query)).await? {
            Reply::UsageStatistics(page) => page.map_err(io::Error::other),
            _ => Err(unexpected()),
        }
    }

    pub async fn save_model_catalog(
        &self,
        backend: BackendId,
        providers: Vec<ModelProvider>,
    ) -> io::Result<()> {
        match self.catalog(Request::Save { backend, providers }).await? {
            Reply::Saved(result) => result.map_err(io::Error::other),
            _ => Err(unexpected()),
        }
    }
}
