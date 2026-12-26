use super::*;
use crate::shared_session::{
    activity::{Cursor, View},
    WRITE_TIMEOUT,
};
use e_runtime::{
    lan::quinn::SendStream,
    session_activity::{Key, Mount},
};

impl Link {
    pub(super) async fn activity(
        &self,
        readers: &ReaderSlots,
        mounts: Vec<Mount>,
        output: SendStream,
    ) -> Result<()> {
        tokio::select! {
            biased;
            _ = output.stopped() => Ok(()),
            result = async {
                let _slot = readers.acquire().await?;
                self.publish_activity(mounts, output).await
            } => result,
        }
    }

    async fn publish_activity(&self, mounts: Vec<Mount>, mut output: SendStream) -> Result<()> {
        let mut retired = self.retired.subscribe();
        let mut scopes = HashMap::new();
        for mount in mounts {
            let (scope, _) = self.scope(&mount.workspace, mount.revision)?;
            scopes.insert(scope.workspace.clone().into_os_string(), mount);
        }
        let mut updates = self.service.0.activity.subscribe();
        let mut cursor = Cursor::default();
        loop {
            retired.borrow_and_update();
            scopes.retain(|_, m| self.scope(&m.workspace, m.revision).is_ok());
            let current: View = updates
                .borrow_and_update()
                .iter()
                .filter_map(|(id, live)| {
                    let mount = scopes.get(live.workspace.as_os_str())?;
                    live.shared.then(|| {
                        (
                            Key {
                                mount: Some(mount.clone()),
                                conversation: id.as_str().into(),
                            },
                            live.clone(),
                        )
                    })
                })
                .collect();
            // Check exact picker membership, not the creator exception for unsaved sessions.
            // A lease fixes membership until retirement or a workspace migration.
            for (key, live) in &current {
                if !cursor.known(key, live) {
                    let mount = key.mount.as_ref().context("missing mount")?;
                    let check = self
                        .catalog
                        .resolve(&mount.workspace, Some(&key.conversation))
                        .await;
                    let root = self
                        .checked(&mount.workspace, mount.revision, check)
                        .await?;
                    ensure!(
                        root.as_os_str() == live.workspace.as_os_str(),
                        "membership changed"
                    );
                }
            }
            if let Some(frame) = cursor.diff(current) {
                for (key, value) in &frame.changes {
                    if value.is_none() {
                        continue;
                    }
                    let mount = key.mount.as_ref().context("missing mount")?;
                    let (scope, _) = self.scope(&mount.workspace, mount.revision)?;
                    let check = self
                        .catalog
                        .activity_root(mount.workspace.clone(), scope.workspace.clone())
                        .await;
                    self.checked(&mount.workspace, mount.revision, check)
                        .await?;
                }
                // A link-wide notification must only cancel writes exposing a retired grant.
                // Leave it pending on the main receiver so the next diff emits removals.
                let mut guard = retired.clone();
                let revoked = guard.wait_for(|_| {
                    let mounts = self.mounts.lock().unwrap();
                    frame.changes.iter().any(|(key, value)| {
                        value.is_some()
                            && key.mount.as_ref().is_none_or(|m| {
                                !mounts.active.contains_key(&m.workspace)
                                    || mounts.revision(&m.workspace) != m.revision
                            })
                    })
                });
                tokio::select! {
                    biased;
                    _ = revoked => return Ok(()),
                    result = timeout(WRITE_TIMEOUT, streams::activity::send(&mut output, &frame)) => result??,
                }
            }
            tokio::select! {
                _ = retired.changed() => (),
                result = updates.changed() => result?,
            }
        }
    }
}
