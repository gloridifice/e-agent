use super::*;
use crate::host_catalog::HostCatalog;
use anyhow::{ensure, Result};
use e_runtime::host_catalog::WorkspaceId;
#[cfg(feature = "lan")]
use e_runtime::session_client::remote::Open;
use std::{collections::HashSet, path::PathBuf};

/// One incarnation of an authorized mount. A created, still-unsaved conversation
/// does not appear in the recoverable picker; only its creator can reopen it here.
pub(crate) struct Scope {
    pub workspace: PathBuf,
    pub catalog: HostCatalog,
    pub id: WorkspaceId,
    created: Arc<Mutex<HashSet<String>>>,
}

impl Scope {
    #[cfg(any(feature = "lan", test))]
    pub async fn open(catalog: HostCatalog, id: WorkspaceId) -> Result<Arc<Self>> {
        let workspace = catalog.resolve(&id, None).await?;
        Ok(Arc::new(Self {
            workspace,
            catalog,
            id,
            created: Default::default(),
        }))
    }

    pub async fn check(&self, conversation: Option<&str>) -> Result<()> {
        let conversation = conversation.filter(|id| !self.created.lock().unwrap().contains(*id));
        let path = self.catalog.resolve(&self.id, conversation).await?;
        ensure!(path == self.workspace, "workspace changed");
        Ok(())
    }

    pub fn created(&self, conversation: &str) -> Result<()> {
        let mut entries = self.created.lock().unwrap();
        ensure!(entries.len() < 1024, "too many conversations on this mount");
        entries.insert(conversation.to_owned());
        Ok(())
    }

    #[cfg(feature = "lan")]
    pub async fn target(&self, open: Open) -> Result<AttachTarget> {
        ensure!(open.workspace() == self.id.0, "workspace mismatch");
        match open {
            Open::Observe {
                conversation,
                cursor,
                ..
            } => {
                self.check(Some(&conversation)).await?;
                Ok(AttachTarget::Existing {
                    conversation,
                    cursor,
                })
            }
            Open::Create { route, .. } => self.catalog.new_target(&self.id, Some(&route)).await,
        }
    }
}
