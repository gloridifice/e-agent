//! Admission from the authenticated gateway, never from a client preamble.
#[cfg(feature = "lan")]
mod link;
#[cfg(feature = "lan")]
pub(super) use link::Link;
mod scope;
pub(super) use scope::Scope;
#[cfg(test)]
mod tests;
use super::*;
use e_runtime::{
    agent::{InteractionEvent, SessionEvent},
    shared_session::Update,
    AgentEvent,
};

#[cfg(any(feature = "lan", test))]
impl Drop for RemoteHold {
    fn drop(&mut self) {
        let mut sessions = self.registry.sessions.lock().unwrap();
        if sessions
            .links
            .get(&self.name)
            .is_some_and(|tx| tx.subscribe().same_channel(&self.link))
        {
            sessions.links.remove(&self.name);
        }
    }
}

pub(super) struct Remote {
    pub link: watch::Receiver<()>,
    pub scope: Arc<Scope>,
    #[cfg(feature = "lan")]
    pub content: Option<Arc<content::Content>>,
    pub creating: bool,
    pub evict: Arc<tokio::sync::Notify>,
}

#[cfg(any(feature = "lan", test))]
impl Service {
    /// Keep this guard through transport recovery, not just while streams are open.
    pub(crate) fn hold_remote(&self, link: &str) -> io::Result<RemoteHold> {
        let attachment = self.0.lifecycle.reserve(None).ok_or_else(closed_service)?;
        let mut sessions = self.0.sessions.lock().unwrap();
        if link.is_empty() || sessions.links.contains_key(link) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid or duplicate remote link",
            ));
        }
        let (tx, rx) = watch::channel(());
        sessions.links.insert(link.to_owned(), tx);
        attachment.confirm();
        Ok(RemoteHold {
            registry: self.0.clone(),
            name: link.to_owned(),
            link: rx,
            _attachment: attachment,
        })
    }

    /// The gateway resolves membership, workspace and route on this host.
    pub(super) async fn serve_remote(
        &self,
        stream: (e_runtime::local_ipc::Reader, e_runtime::local_ipc::Writer),
        target: AttachTarget,
        link: String,
        scope: Arc<Scope>,
        #[cfg(feature = "lan")] content: Option<Arc<content::Content>>,
    ) -> io::Result<()> {
        let mut active = self
            .0
            .sessions
            .lock()
            .unwrap()
            .links
            .get(&link)
            .map(watch::Sender::subscribe)
            .ok_or_else(|| io::Error::from(io::ErrorKind::PermissionDenied))?;
        let creating = match &target {
            AttachTarget::Existing { .. } => false,
            AttachTarget::NewPi {
                cwd: Some(path),
                project_approval: None,
                ..
            }
            | AttachTarget::NewCodex {
                cwd: Some(path), ..
            }
            | AttachTarget::NewClaude {
                cwd: Some(path), ..
            }
            | AttachTarget::NewCursor {
                cwd: Some(path), ..
            }
            | AttachTarget::NewOmp {
                cwd: Some(path),
                executable: None,
                ..
            }
            | AttachTarget::NewDsh {
                cwd: Some(path),
                executable: None,
            }
            | AttachTarget::NewAntigravity {
                cwd: Some(path), ..
            } if *path == scope.workspace => true,
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        };
        let attachment = self.0.lifecycle.reserve(None).ok_or_else(closed_service)?;
        self.prompts().await?;
        let evict = Arc::new(tokio::sync::Notify::new());
        let remote = Remote {
            link: active.clone(),
            scope,
            #[cfg(feature = "lan")]
            content,
            creating,
            evict: evict.clone(),
        };
        tokio::select! {
            biased;
            _ = active.changed() => Ok(()),
            _ = evict.notified() => Ok(()),
            result = self.subscribe(stream, target, None, Some(remote), attachment) => result,
        }
    }

    /// Close admission before waiting for serialized release of live and reserved leases.
    pub(crate) async fn release_remote(&self, link: &str) {
        let (link, actors) = {
            let mut sessions = self.0.sessions.lock().unwrap();
            let Some(rx) = sessions.links.get(link).map(watch::Sender::subscribe) else {
                return;
            };
            sessions.links.remove(link);
            let actors = sessions
                .entries
                .values()
                .map(|session| session.tx.clone())
                .collect::<Vec<_>>();
            (rx, actors)
        };
        futures_util::future::join_all(actors.into_iter().map(|tx| {
            let link = link.clone();
            async move {
                let (done, released) = oneshot::channel();
                if tx.send(Command::ReleaseRemote { link, done }).await.is_ok() {
                    let _ = released.await;
                }
            }
        }))
        .await;
    }
}

mod projection;
pub(super) use projection::{
    expand_edit, project, prompt as projected_prompt, retained_body_len,
    session_id as projected_session_id, visible_questions, visible_review,
};
