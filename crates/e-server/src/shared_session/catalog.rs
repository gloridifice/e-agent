use std::{io, time::Duration};

use e_runtime::{
    bot::prompts::Action,
    local_catalog::{Reply, Request, Window},
    local_ipc::Connection,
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
        let hold = self
            .0
            .lifecycle
            .reserve(connection.peer_pid())
            .ok_or_else(closed_service)?;
        hold.confirm();
        let mut stop = self.0.lifecycle.stop_signal();
        // A submitted edit can commit even if the caller disconnects. Finish it
        // and invalidate other local views; native probes are still cancellable.
        let editing = match &request {
            Request::Bot(bot) => bot.is_edit(),
            Request::BotPrompts(request) => matches!(request.action, Action::Save(_)),
            Request::ProjectMemory(request) => request.is_edit(),
            Request::ProjectMemoryPreference(preference) => {
                !matches!(preference, e_runtime::project_memory::Preference::Read)
            }
            _ => false,
        };
        let reply = tokio::select! {
            biased;
            _ = stop.wait_for(|stopping| *stopping) => return Ok(()),
            _ = connection.recv::<serde::de::IgnoredAny>(), if !editing => return Ok(()),
            result = timeout(Duration::from_secs(180), self.catalog_reply(request)) => result??,
        };
        if editing
            && matches!(
                reply,
                Reply::Bot(Ok(_))
                    | Reply::BotPrompts(Ok(_))
                    | Reply::ProjectMemory(Ok(_))
                    | Reply::ProjectMemoryPreference(Ok(_))
            )
        {
            self.0.catalog_changed.send_replace(());
        }
        timeout(WRITE_TIMEOUT, connection.send(&reply)).await?
    }

    async fn catalog_reply(&self, request: Request) -> io::Result<Reply> {
        match &request {
            Request::Installed => e_runtime::platform::refresh_search_path(Duration::ZERO).await,
            Request::Models { .. } => {
                e_runtime::platform::refresh_search_path(Duration::from_secs(10)).await;
            }
            Request::Usage { .. } => e_runtime::platform::prepare_search_path().await,
            _ => {}
        }
        Ok(match request {
            Request::ProjectMemory(request) => Reply::ProjectMemory(
                self.0
                    .store
                    .project_memory(request)
                    .await
                    .map_err(|e| e.to_string()),
            ),
            Request::ProjectMemoryPreference(request) => Reply::ProjectMemoryPreference(
                self.0
                    .memory_policy
                    .clone()
                    .request(request)
                    .await
                    .map_err(|e| e.to_string()),
            ),
            Request::BotPrompts(request) => Reply::BotPrompts(
                self.prompts()
                    .await?
                    .bot_page(&self.0.store, request)
                    .await
                    .map_err(|error| error.to_string()),
            ),
            Request::Bot(request) => Reply::Bot(
                self.0
                    .store
                    .bot_request(request)
                    .await
                    .map(|mut snapshot| {
                        let sessions = self.0.sessions.lock().unwrap();
                        for (id, session) in &sessions.entries {
                            if let Some(target) = session.presence.target.borrow().as_ref() {
                                snapshot.live.insert(id.as_str().to_owned(), target.clone());
                            }
                        }
                        snapshot
                    })
                    .map_err(|error| error.to_string()),
            ),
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
