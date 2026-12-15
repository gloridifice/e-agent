use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, UNIX_EPOCH},
};

use e_agent::storage::{resolve_state_root, ConversationId, Inspection, PAGE_SIZE};
use e_runtime::{
    local_ipc::Endpoint,
    shared_session::{ClientMessage, PresenceSnapshot, MAX_PRESENCE_IDS},
};
use e_tui::{
    agent::SessionSummary,
    input_page::{ApplicationResumeRow, InputPage},
    runtime::RuntimeState,
};
use tokio::{sync::mpsc, task::JoinHandle, time::timeout};

const _: () = assert!(PAGE_SIZE <= MAX_PRESENCE_IDS);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) enum Update {
    List(Result<Vec<ApplicationResumeRow>, String>),
    Presence(PresenceSnapshot),
}

pub(crate) struct Picker {
    generation: u64,
    updates: mpsc::Receiver<Update>,
    task: JoinHandle<()>,
}

impl Picker {
    pub(crate) fn sync(
        picker: &mut Option<Self>,
        state: &Mutex<RuntimeState>,
        state_dir: Option<&Path>,
        scope: impl FnOnce() -> (ConversationId, PathBuf),
    ) {
        let generation = match state
            .lock()
            .unwrap()
            .interaction
            .input_page
            .as_ref()
            .map(|s| &s.page)
        {
            Some(InputPage::Resume(page)) => page.application_generation(),
            _ => None,
        };
        if picker.as_ref().map(|picker| picker.generation) == generation {
            return;
        }
        *picker = generation.map(|generation| {
            let (current, cwd) = scope();
            let state_dir = state_dir.map(Path::to_owned);
            let (send, updates) = mpsc::channel(1);
            let task = tokio::spawn(async move {
                let list = load(state_dir.as_deref(), current, cwd).await;
                let conversations = list.as_ref().ok().map(|rows| {
                    rows.iter()
                        .map(|row| row.session.id.clone())
                        .collect::<Vec<_>>()
                });
                if send
                    .send(Update::List(list.map_err(|err| err.to_string())))
                    .await
                    .is_ok()
                {
                    if let Some(conversations) = conversations.filter(|ids| !ids.is_empty()) {
                        let _ = watch_presence(state_dir, conversations, &send).await;
                        let _ = send
                            .send(Update::Presence(PresenceSnapshot { rows: Vec::new() }))
                            .await;
                    }
                }
            });
            Picker {
                generation,
                updates,
                task,
            }
        });
    }

    pub(crate) async fn next(picker: &mut Option<Self>) -> (u64, Update) {
        if let Some(picker) = picker {
            if let Some(update) = picker.updates.recv().await {
                return (picker.generation, update);
            }
        }
        std::future::pending().await
    }

    pub(crate) fn apply(state: &Mutex<RuntimeState>, generation: u64, update: Update) {
        let mut state = state.lock().unwrap();
        let Some(InputPage::Resume(page)) =
            state.interaction.input_page.as_mut().map(|s| &mut s.page)
        else {
            return;
        };
        if page.application_generation() != Some(generation) {
            return;
        }
        match update {
            Update::List(list) => page.apply_application_list(list),
            Update::Presence(snapshot) => {
                let rows: std::collections::HashMap<_, _> = snapshot.rows.into_iter().collect();
                let changes: Vec<_> = page
                    .sessions
                    .iter()
                    .map(|session| (session.id.clone(), rows.get(&session.id).copied()))
                    .collect();
                page.update_application_presence(
                    changes
                        .iter()
                        .map(|(id, presence)| (id.as_str(), *presence)),
                );
            }
        }
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn load(
    state_dir: Option<&Path>,
    current: ConversationId,
    cwd: PathBuf,
) -> anyhow::Result<Vec<ApplicationResumeRow>> {
    let inspection = Inspection::new(state_dir.map(Path::to_owned));
    let (cwd, checkout) = match inspection.conversation_info(current.clone()).await? {
        Some(info) => (info.workspace, info.checkout),
        None => {
            let checkout = if inspection.is_scratch_workspace(cwd.clone()).await? {
                None
            } else {
                e_server::worktrees::discover(&cwd).await?
            };
            (cwd, checkout)
        }
    };
    Ok(inspection
        .recent_for_picker(&cwd, checkout.as_ref().map(|checkout| &checkout.project))
        .await?
        .into_iter()
        .map(|row| ApplicationResumeRow {
            session: SessionSummary {
                id: row.id.as_str().to_owned(),
                title: row.title,
                live: row.id == current,
                created_at: 0,
                modified_at: row.activity_unix_ms.and_then(|ms| {
                    let elapsed = Duration::from_millis(ms.try_into().ok()?);
                    UNIX_EPOCH.checked_add(elapsed)
                }),
            },
            workspace: row.workspace,
        })
        .collect())
}

async fn watch_presence(
    state_dir: Option<PathBuf>,
    conversations: Vec<String>,
    updates: &mpsc::Sender<Update>,
) -> anyhow::Result<()> {
    let (mut connection, initial) = timeout(CONNECT_TIMEOUT, async {
        let endpoint = tokio::task::spawn_blocking(move || {
            Endpoint::new(resolve_state_root(state_dir)?).map_err(anyhow::Error::from)
        })
        .await??;
        let mut connection = endpoint.connect().await?;
        connection
            .send(&ClientMessage::WatchPresence { conversations })
            .await?;
        let initial = connection.recv::<PresenceSnapshot>().await?;
        Ok::<_, anyhow::Error>((connection, initial))
    })
    .await??;
    let mut snapshot = initial;
    while let Some(presence) = snapshot {
        updates.send(Update::Presence(presence)).await?;
        snapshot = connection.recv().await?;
    }
    Ok(())
}
