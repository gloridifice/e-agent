#[cfg(feature = "local-catalog")]
mod catalog;

use std::{io, path::Path, sync::Arc};

use e_runtime::{
    component_theme::ComponentTheme,
    local_ipc::Endpoint,
    prompt::{Frontend, Publish, Settings},
    session_client::{self, Advertisement, Attachment, ResumePoint, SessionClient},
    shared_session::{AttachTarget, ClientMessage, ServiceStatus},
};

/// Only the local host may launch a sibling service or advertise local prompt sections.
#[derive(Clone)]
pub struct LocalHost {
    endpoint: Arc<Endpoint>,
    frontend: Frontend,
    publish: Publish,
    theme: Arc<tokio::sync::Mutex<Option<ComponentTheme>>>,
}

impl LocalHost {
    pub fn new(endpoint: Endpoint, frontend: Frontend, publish: Publish) -> Self {
        Self {
            endpoint: Arc::new(endpoint),
            frontend,
            publish,
            theme: Default::default(),
        }
    }

    pub fn state_dir(&self) -> &Path {
        self.endpoint.state_dir()
    }

    #[cfg(feature = "lan")]
    pub(crate) fn endpoint(&self) -> Arc<Endpoint> {
        self.endpoint.clone()
    }

    #[cfg(feature = "lan")]
    pub async fn management(&self) -> io::Result<e_runtime::local_ipc::Connection> {
        let mut connection = self.endpoint.connect_or_launch().await?;
        connection
            .send(&e_runtime::shared_session::ClientMessage::ManageHost)
            .await?;
        Ok(connection)
    }

    /// Observe an existing service without starting one to read offline history.
    pub async fn watch_catalog(&self) -> io::Result<e_runtime::local_ipc::Connection> {
        let mut connection = self.endpoint.connect().await?;
        connection
            .send(&e_runtime::shared_session::ClientMessage::WatchCatalog)
            .await?;
        Ok(connection)
    }

    /// Query the running service without starting one. No listener is not an error.
    pub async fn inspect_service(&self) -> io::Result<Option<ServiceStatus>> {
        let mut connection = match self.endpoint.connect().await {
            Ok(connection) => connection,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        connection.send(&ClientMessage::InspectService).await?;
        connection
            .recv()
            .await?
            .map(Some)
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))
    }

    pub async fn prompt_settings(&self) -> io::Result<Settings> {
        session_client::prompt_settings(&self.endpoint, self.frontend).await
    }

    /// Publish to the running local service without starting it just for a palette.
    pub async fn publish_theme(&self, theme: &ComponentTheme) -> io::Result<()> {
        theme.validate().map_err(io::Error::other)?;
        let mut current = self.theme.lock().await;
        *current = Some(theme.clone());
        self.send_theme(theme).await
    }

    async fn send_theme(&self, theme: &ComponentTheme) -> io::Result<()> {
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let mut connection = self.endpoint.connect().await?;
            connection
                .send(&ClientMessage::PublishTheme {
                    theme: Box::new(theme.clone()),
                })
                .await?;
            connection
                .recv::<Result<(), String>>()
                .await?
                .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?
                .map_err(io::Error::other)
        })
        .await?
    }

    async fn refresh_theme(&self) {
        if let Some(theme) = self.theme.lock().await.as_ref() {
            let _ = self.send_theme(theme).await;
        }
    }

    pub async fn permission_level(&self) -> io::Result<e_runtime::PermissionLevel> {
        session_client::permission_level(&self.endpoint).await
    }

    pub async fn attach(&self, target: AttachTarget) -> io::Result<(SessionClient, Attachment)> {
        let connection = self.endpoint.connect_or_launch().await?;
        self.refresh_theme().await;
        session_client::attach(connection, target, self.advertisement()).await
    }

    pub async fn resume(&self, point: &ResumePoint) -> io::Result<(SessionClient, Attachment)> {
        let connection = self.endpoint.connect_or_launch().await?;
        self.refresh_theme().await;
        point.reconnect(connection, self.advertisement()).await
    }

    fn advertisement(&self) -> Advertisement {
        Advertisement::Prompts(self.frontend, self.publish)
    }
}

#[cfg(all(test, feature = "local-catalog"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn inspect_service_does_not_launch_for_an_offline_state_root() {
        let root = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::new(root.path().join("state")).unwrap();
        let client = LocalHost::new(endpoint, Frontend::Desktop, |_| Ok(Vec::new()));
        assert!(client.inspect_service().await.unwrap().is_none());
    }
}
