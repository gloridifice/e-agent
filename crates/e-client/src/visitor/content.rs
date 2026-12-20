use super::*;
use e_runtime::{
    remote_resources::{Occurrence, Resource, ResourceKind, UploadKind, UploadSource},
    session_client::{Intent, StagedFiles},
};
use std::io;

impl RemoteWorkspace {
    pub async fn branch(&self) -> Result<Option<(Mount, e_runtime::host_catalog::Branch)>> {
        match self
            .read(Request::Branch {
                workspace: self.id(),
                revision: self.revision,
            })
            .await?
        {
            Reply::Branch(branch) => Ok(branch
                .filter(|b| b.valid())
                .map(|b| (self.mount.clone(), b))),
            _ => bail!("branch unavailable"),
        }
    }

    pub fn stage_files(
        &self,
        client: &SessionClient,
        intent: Intent,
        files: Vec<(u64, UploadKind, UploadSource)>,
    ) -> impl std::future::Future<Output = io::Result<StagedFiles>> + Send + 'static {
        let upload = client.stage_files(
            self.connection.clone(),
            &self.key().workspace,
            intent,
            files,
        );
        let workspace = self.clone();
        async move {
            if !workspace.live() {
                return Err(io::Error::other("workspace offline"));
            }
            let staged = upload.await?;
            if !workspace.live() {
                return Err(io::Error::other("workspace retired"));
            }
            Ok(staged)
        }
    }

    /// Capture the exact subscription without borrowing its interactive reader across I/O.
    pub fn resource(
        &self,
        client: &SessionClient,
        occurrence: Occurrence,
        kind: ResourceKind,
    ) -> impl std::future::Future<Output = Result<(Resource, Vec<u8>)>> + Send + 'static {
        let session = client.remote_stream(self.connection.clone(), &self.key().workspace);
        let workspace = self.clone();
        async move {
            ensure!(workspace.live(), "workspace offline");
            let result = workspace
                .connection
                .download(session?, occurrence, kind)
                .await?;
            ensure!(workspace.live(), "workspace retired");
            Ok(result)
        }
    }
}
