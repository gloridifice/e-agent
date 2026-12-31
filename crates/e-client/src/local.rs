#[cfg(feature = "local-catalog")]
mod catalog;

use std::{io, path::Path, sync::Arc};

use e_runtime::{
    local_ipc::Endpoint,
    prompt::{Frontend, Publish, Settings},
    session_client::{self, Advertisement, Attachment, ResumePoint, SessionClient},
    shared_session::{AttachTarget, ClientMessage, ServiceStatus},
};

/// Only the local host may launch a sibling service or advertise local prompt sections.
#[derive(Clone)]
pub struct LocalHost {
    endpoint: Arc<Endpoint>,
    #[cfg(any(feature = "local-catalog", feature = "lan", feature = "direct"))]
    pub(crate) activity_wake: Arc<tokio::sync::Notify>,
    frontend: Frontend,
    publish: Publish,
}

impl LocalHost {
    pub fn new(endpoint: Endpoint, frontend: Frontend, publish: Publish) -> Self {
        Self {
            endpoint: Arc::new(endpoint),
            #[cfg(any(feature = "local-catalog", feature = "lan", feature = "direct"))]
            activity_wake: Arc::default(),
            frontend,
            publish,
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

    #[cfg(any(feature = "local-catalog", feature = "lan", feature = "direct"))]
    pub(crate) async fn watch_activity(&self) -> io::Result<e_runtime::local_ipc::Connection> {
        let mut connection = self.endpoint.connect().await?;
        connection.send(&ClientMessage::WatchActivity).await?;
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

    pub async fn permission_level(&self) -> io::Result<e_runtime::PermissionLevel> {
        session_client::permission_level(&self.endpoint).await
    }

    pub async fn attach(&self, target: AttachTarget) -> io::Result<(SessionClient, Attachment)> {
        let connection = self.endpoint.connect_or_launch().await?;
        #[cfg(any(feature = "local-catalog", feature = "lan", feature = "direct"))]
        self.activity_wake.notify_one();
        session_client::attach(connection, target, self.advertisement()).await
    }

    pub async fn resume(&self, point: &ResumePoint) -> io::Result<(SessionClient, Attachment)> {
        let connection = self.endpoint.connect_or_launch().await?;
        #[cfg(any(feature = "local-catalog", feature = "lan", feature = "direct"))]
        self.activity_wake.notify_one();
        point.reconnect(connection, self.advertisement()).await
    }

    fn advertisement(&self) -> Advertisement {
        Advertisement::Prompts(self.frontend, self.publish)
    }
}

#[cfg(all(test, feature = "local-catalog"))]
mod tests {
    use super::*;

    fn private_root() -> io::Result<tempfile::TempDir> {
        let temp = &mut tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            temp.permissions(std::fs::Permissions::from_mode(0o700));
        }
        temp.tempdir_in(e_runtime::platform::paths::storage_path(
            std::env::temp_dir(),
        ))
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn bot_edits_refresh_the_catalog_without_a_worker(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use e_runtime::bot::{
            prompts::{Action, Edit, Override, Request as PromptRequest},
            Request,
        };
        use e_server::{shared_session::Service, storage::Store};
        use tokio::{
            task::JoinSet,
            time::{timeout, Duration},
        };

        let root = private_root()?;
        let cwd = root.path().join("project");
        std::fs::create_dir(&cwd)?;
        let endpoint = Endpoint::new(root.path().join("state"))?;
        let mut listener = endpoint.listen()?;
        let service = Service::new(Store::open(Some(endpoint.state_dir().into())).await?);
        let client = LocalHost::new(endpoint, Frontend::Desktop, |_| Ok(Vec::new()));
        let mut connections = JoinSet::new();
        let exercise = async {
            let mut observer = client.watch_catalog().await?;
            assert_eq!(observer.recv::<()>().await?, Some(()));
            let created = client.bot(Request::Create { cwd: cwd.clone() }).await?;
            let id = created
                .selected
                .expect("create selects the saved coordinator");
            assert_eq!(observer.recv::<()>().await?, Some(()));
            use e_runtime::project_memory::{Operation, Request as MemoryRequest, Target};
            client
                .project_memory(MemoryRequest {
                    target: Target::Workspace(cwd.clone()),
                    operation: Some(Operation::Remember {
                        text: "Verify the report".into(),
                        pinned: true,
                    }),
                })
                .await?;
            assert_eq!(observer.recv::<()>().await?, Some(()));
            let listed = client.bot(Request::List).await?;
            assert_eq!(listed.profiles[0].id, id);
            let facts = client
                .project_memory(MemoryRequest {
                    target: Target::Bot(id.clone()),
                    operation: None,
                })
                .await?;
            assert_eq!(facts[0].text, "Verify the report");
            let query = |action| PromptRequest {
                id: id.clone(),
                action,
            };
            let page = client.bot_prompts(query(Action::Load)).await?;
            let save = |module: &str, text: &str| {
                let mut after = page.settings.clone();
                after.global.insert(
                    module.into(),
                    Override {
                        enabled: true,
                        text: Some(text.into()),
                    },
                );
                query(Action::Save(Edit {
                    before: page.settings.clone(),
                    after,
                }))
            };
            for bad in [
                save("identity", "override"),
                save("unknown", "test"),
                save(
                    "history",
                    &"🦀".repeat(e_runtime::bot::prompts::MAX_MODULE_BYTES / '🦀'.len_utf8() + 1),
                ),
            ] {
                assert!(client.bot_prompts(bad).await.is_err());
            }
            let updated = client
                .bot_prompts(save("custom", "Local test instruction"))
                .await?;
            assert!(updated.preview.ends_with("Local test instruction"));
            assert_eq!(observer.recv::<()>().await?, Some(()));
            let (_session, attached) = session_client::attach(
                client.endpoint.connect().await?,
                AttachTarget::Existing {
                    conversation: id.clone(),
                    cursor: None,
                },
                Advertisement::Standard,
            )
            .await?;
            assert_eq!(attached.conversation, id);
            assert_eq!(
                attached.cwd.canonicalize()?,
                cwd.canonicalize()?,
                "the coordinator must attach in the original project"
            );
            assert!(attached.binding.is_none() && attached.control.controller);
            Ok::<_, io::Error>(())
        };
        tokio::pin!(exercise);
        timeout(Duration::from_secs(15), async {
            loop {
                tokio::select! {
                    result = &mut exercise => break result?,
                    incoming = listener.accept() => {
                        let incoming = incoming?;
                        let service = service.clone();
                        connections.spawn(async move { service.serve(incoming.negotiate().await?).await });
                    }
                }
            }
            // Dropping the clients with unread updates can reset a Unix socket.
            while let Some(done) = connections.join_next().await {
                if let Err(error) = done?
                    && !matches!(error.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset)
                {
                    return Err(error);
                }
            }
            service.shutdown().await;
            Ok::<_, io::Error>(())
        }).await??;
        Ok(())
    }

    #[tokio::test]
    async fn inspect_service_does_not_launch_for_an_offline_state_root() {
        let root = private_root().unwrap();
        let endpoint = Endpoint::new(root.path().join("state")).unwrap();
        let client = LocalHost::new(endpoint, Frontend::Desktop, |_| Ok(Vec::new()));
        assert!(client.inspect_service().await.unwrap().is_none());
    }
}
