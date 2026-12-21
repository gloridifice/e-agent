use std::{io, time::Duration};

use e_runtime::{
    local_catalog::{Reply, Request, Window},
    local_ipc::Connection,
    BackendId,
};
use tokio::time::timeout;

use super::{closed_service, Service, WRITE_TIMEOUT};
use crate::{model_probes, usage};

impl Service {
    pub(super) async fn catalog(
        &self,
        mut connection: Connection,
        request: Request,
    ) -> io::Result<()> {
        let hold = self.0.lifecycle.reserve().ok_or_else(closed_service)?;
        hold.confirm();
        let mut stop = self.0.lifecycle.stop_signal();
        // Each probe owns its connection. Disabling a registration drops it and
        // cancels the native future, including any transport retry delay.
        let reply = tokio::select! {
            biased;
            _ = stop.wait_for(|stopping| *stopping) => return Ok(()),
            _ = connection.recv::<serde::de::IgnoredAny>() => return Ok(()),
            result = timeout(Duration::from_secs(180), self.catalog_reply(request)) => result??,
        };
        timeout(WRITE_TIMEOUT, connection.send(&reply)).await?
    }

    async fn catalog_reply(&self, request: Request) -> io::Result<Reply> {
        Ok(match request {
            Request::Installed => Reply::Installed(
                tokio::task::spawn_blocking(model_probes::installed_agents)
                    .await
                    .map_err(io::Error::other)?,
            ),
            Request::Models { backend, cwd } => Reply::Models(
                model_probes::discover_desktop(backend, cwd)
                    .await
                    .map_err(|error| error.kind),
            ),
            Request::Usage { backend, cwd } => {
                Reply::Usage(usage::read(backend, &cwd).await.map(|windows| {
                    windows
                        .into_iter()
                        .map(|window| Window {
                            group: window.group,
                            minutes: window.minutes,
                            remaining: window.remaining,
                            reset_unix_ms: window.resets_at.map(|time| time.timestamp_millis()),
                        })
                        .collect()
                }))
            }
            Request::UsageStatistics(query) => Reply::UsageStatistics(
                self.0
                    .store
                    .usage_statistics(query)
                    .await
                    .map_err(|error| error.to_string()),
            ),
            Request::Save {
                backend: BackendId::Dsh,
                ..
            } => Reply::Saved(Err("no detached DSH catalog".into())),
            Request::Save { backend, providers } => Reply::Saved(
                self.0
                    .store
                    .save_detached_model_catalog(backend, &providers)
                    .await
                    .map_err(|error| error.to_string()),
            ),
        })
    }
}
