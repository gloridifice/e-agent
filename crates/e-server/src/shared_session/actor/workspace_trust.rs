use super::*;
use e_runtime::shared_session::{WorkspaceTrustKey, WorkspaceTrustReview};

pub(super) struct Pending {
    pub key: WorkspaceTrustKey,
    owner: (u64, u64),
    source: Option<Binding>,
    automatic: bool,
    proof: Option<cursor::TrustProof>,
}

const CANCELLED: &str = "Cursor workspace trust cancelled; the message was not sent";
const EXPIRED: &str = "Cursor workspace trust expired; the message was not sent";

impl Actor {
    pub(super) fn review_workspace_trust(&mut self, event: RuntimeEvent) -> anyhow::Result<()> {
        ensure!(
            self.workspace_trust.is_none(),
            "Cursor workspace trust was already requested"
        );
        let entry = self
            .scheduler
            .head()
            .filter(|entry| {
                entry.phase == SubmissionPhase::Preparing
                    && entry.route.backend == BackendId::Cursor
            })
            .context("No owned Cursor submission for workspace trust")?;
        let owner = self.scheduler.trust_owner(entry.id)
            .filter(|&(client, generation)| !self.subscriptions.remote(client) && self.subscriptions.owns_live(client, generation))
            .context("Cursor requires workspace trust from the submitting controller; the message was not sent")?;
        let key = WorkspaceTrustKey {
            candidate: event.binding,
            submission: entry.id,
        };
        let source = self.binding();
        let workspace = self.bindings.review_trust(event)?;
        let automatic = self.can_trust_selected_workspace(owner);
        #[cfg(feature = "acceptance")]
        crate::acceptance::voxel(
            "cursor_trust_refusal",
            (&workspace, key.candidate, key.submission, automatic),
        );
        let reply = ServerMessage::WorkspaceTrustRequired {
            review: WorkspaceTrustReview {
                key,
                generation: owner.1,
                source,
                workspace,
            },
        };
        measure(&reply)?;
        self.workspace_trust = Some(Pending {
            key,
            owner,
            source,
            automatic,
            proof: None,
        });
        if !automatic {
            self.direct(owner.0, Arc::new(reply));
        }
        Ok(())
    }

    fn can_trust_selected_workspace(&self, owner: (u64, u64)) -> bool {
        self.selected_workspace
            .as_ref()
            .is_some_and(|(controller, workspace)| {
                *controller == owner
                    && self.policy.snapshot().level() == e_runtime::PermissionLevel::Full
                    && workspace.matches(&self.cwd)
            })
    }

    pub(super) async fn advance_workspace_trust(&mut self) {
        if !self.owns_workspace_trust() {
            self.fail_workspace_trust(EXPIRED).await;
        } else if let Some(pending) = self
            .workspace_trust
            .as_ref()
            .filter(|p| p.automatic && p.proof.is_none())
        {
            let _ = self
                .decide_workspace_trust(pending.owner, pending.key, true)
                .await;
        }
    }

    pub(super) fn owns_workspace_trust(&self) -> bool {
        let Some(pending) = &self.workspace_trust else {
            return true;
        };
        let (client, generation) = pending.owner;
        let binding = self.binding();
        let prepared = binding == pending.source
            && match pending.source {
                Some(source) => {
                    self.owns_switch() && self.facts().check(Operation::Handoff(source)).is_ok()
                }
                None => self.bindings.starting(),
            };
        let committed = binding == Some(pending.key.candidate) && pending.proof.is_some();
        self.subscriptions.owns_live(client, generation)
            && (prepared || committed)
            && self.scheduler.head().is_some_and(|entry| {
                entry.id == pending.key.submission && entry.phase == SubmissionPhase::Preparing
            })
    }

    pub(super) fn verify_workspace_trust(&self) -> anyhow::Result<()> {
        if let Some(pending) = &self.workspace_trust {
            pending.proof.as_ref().context(EXPIRED)?.verify(&self.cwd)?;
            ensure!(self.owns_workspace_trust(), EXPIRED);
        }
        Ok(())
    }

    pub(super) fn clear_workspace_trust(&mut self) {
        if let Some(pending) = self
            .workspace_trust
            .take()
            .filter(|pending| !pending.automatic && pending.proof.is_none())
        {
            self.direct(
                pending.owner.0,
                Arc::new(ServerMessage::WorkspaceTrustWithdrawn { key: pending.key }),
            );
        }
    }

    pub(super) fn hold_failed_workspace_trust(&mut self) {
        if let Some(pending) = &self.workspace_trust {
            self.scheduler.hold_declined_trust(pending.key.submission);
        }
        self.clear_workspace_trust();
    }

    pub(super) async fn fail_workspace_trust(&mut self, reason: &str) {
        let committed = self
            .workspace_trust
            .as_ref()
            .is_some_and(|pending| self.binding() == Some(pending.key.candidate));
        self.hold_failed_workspace_trust();
        if committed {
            self.retire(reason).await;
            return;
        }
        let detached = self.bindings.starting();
        let cleanup = self.bindings.end_preparation(true).await;
        if detached {
            self.bindings.require_send();
        }
        match cleanup {
            Ok(()) => self.fail_submission(reason, false),
            Err(error) => self.fail_submission(&format!("{reason}; {error}"), false),
        }
    }

    pub(super) async fn decide_workspace_trust(
        &mut self,
        owner: (u64, u64),
        key: WorkspaceTrustKey,
        trust: bool,
    ) -> anyhow::Result<()> {
        let automatic = self
            .workspace_trust
            .as_ref()
            .filter(|p| p.proof.is_none() && p.key == key && p.owner == owner)
            .context(EXPIRED)?
            .automatic;
        if !trust {
            self.fail_workspace_trust(CANCELLED).await;
            return Ok(());
        }
        let result = async {
            ensure!(
                worktrees::available(&self.cwd, self.checkout.as_ref())
                    .await
                    .unwrap_or(false),
                "Cursor workspace changed; the message was not sent"
            );
            if self.bindings.switching() {
                if let Some(event) = self.bindings.pending_source_event()? {
                    if let Err(error) = self.native(event).await {
                        self.retire(&error.to_string()).await;
                    }
                    anyhow::bail!(EXPIRED);
                }
            }
            ensure!(
                self.workspace_trust.is_some() && self.owns_workspace_trust(),
                EXPIRED
            );
            ensure!(
                !automatic || self.can_trust_selected_workspace(owner),
                EXPIRED
            );
            #[cfg(feature = "acceptance")]
            crate::acceptance::voxel(
                "cursor_retry_authorized",
                (&self.cwd, key.candidate, key.submission, automatic),
            );
            self.bindings.trust_workspace(&self.cwd).await
        }
        .await;
        let proof = match result {
            Ok(proof) => proof,
            Err(error) => {
                if self.workspace_trust.is_some() {
                    self.fail_workspace_trust(&error.to_string()).await;
                }
                return Err(error);
            }
        };
        self.workspace_trust
            .as_mut()
            .expect("owned workspace trust")
            .proof = Some(proof);
        if !automatic {
            self.direct(
                owner.0,
                Arc::new(ServerMessage::WorkspaceTrustWithdrawn { key }),
            );
        }
        Ok(())
    }
}
