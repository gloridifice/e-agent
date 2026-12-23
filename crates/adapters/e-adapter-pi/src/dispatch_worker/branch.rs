use std::path::PathBuf;

use e_runtime::{side::SidePreparationResult, NativeContinuation};
use tokio::sync::oneshot;

use super::*;
use crate::side::{PreparedSideFile, SideSessionControl};

pub(super) const BRANCH: Handler<Pi, Branch> = Handler {
    start: prepare,
    register: |h| {
        h.handle(Selector::BranchStatus, status);
        h.response(response);
    },
};

pub(super) struct State {
    staging: Option<PathBuf>,
    cwd: PathBuf,
    owner: Option<Attempt>,
    control: SideSessionControl,
    result: Option<SidePreparationResult>,
    reply: Option<RpcRecord>,
    available: bool,
}

impl State {
    pub fn new(staging: Option<PathBuf>, cwd: PathBuf, available: bool) -> Self {
        Self {
            staging,
            cwd,
            owner: None,
            control: SideSessionControl::default(),
            result: None,
            reply: None,
            available,
        }
    }
}

pub(super) struct Domain<'a> {
    pub state: &'a mut State,
    pub local: &'a Arc<local::Local>,
}

fn status(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Branch(dn) = d.feature else {
        return Err(uncertain());
    };
    let Some(key) = dn.state.owner.filter(|key| view.committed(*key)) else {
        return Ok(vec![]);
    };
    let record = record.ok_or_else(uncertain)?;
    let value: Value = serde_json::from_str(
        record
            .string("statusText")
            .filter(|text| text.len() <= 512 * 1024)
            .ok_or_else(uncertain)?,
    )
    .map_err(|_| uncertain())?;
    if value["sourceId"].as_str() != Some(d.wire.session.as_str()) {
        return Err(uncertain());
    }
    if let Some(result) =
        dn.state
            .control
            .record(record, &d.wire.session, std::time::Instant::now())
    {
        if !view.active(Slot::Branch).any(|owner| owner == key)
            || dn.state.result.replace(result).is_some()
        {
            return Err(uncertain());
        }
    }
    Ok(vec![])
}

fn response(
    d: super::Domain<'_>,
    view: &View<'_, Pi>,
    record: Option<&RpcRecord>,
) -> Result<Effects> {
    let DomainState::Branch(dn) = d.feature else {
        return Err(uncertain());
    };
    let step = response_step(view)?;
    if dn.state.owner != Some(step.key)
        || dn
            .state
            .reply
            .replace(record.ok_or_else(uncertain)?.clone())
            .is_some()
    {
        return Err(uncertain());
    }
    Ok(vec![Effect::Prove(step)])
}

fn prepare(
    _: Context<Pi>,
    mut lease: OpLease<Pi, Branch>,
    Branch(directory, anchor): Branch,
) -> Workflow {
    Box::pin(async move {
        let result = async {
            if !directory.is_absolute() {
                return Err(stale());
            }
            let anchor = anchor
                .as_deref()
                .map(|anchor| {
                    anchor
                        .strip_prefix("pi:")
                        .and_then(|value| value.parse::<u64>().ok())
                        .ok_or_else(stale)
                })
                .transpose()?;
            let key = lease.key();
            let (staging, cwd, local, frame) = lease.transition(|d| {
                let DomainState::Branch(dn) = d.feature else {
                    return Err(stale());
                };
                let staging = dn
                    .state
                    .staging
                    .clone()
                    .filter(|_| dn.state.available)
                    .ok_or_else(|| rejected("Pi side companion is unavailable"))?;
                dn.state.owner = Some(key);
                dn.state.result = None;
                let command = dn
                    .state
                    .control
                    .begin_shared(&d.wire.session, anchor, std::time::Instant::now())
                    .map_err(|_| stale())?;
                Ok((
                    staging,
                    dn.state.cwd.clone(),
                    dn.local.clone(),
                    d.wire.frame(command, Duration::from_secs(75))?,
                ))
            })??;
            lease.exchange(frame).await?;
            let reply = take_reply(&lease)?;
            if !super::handled(&reply) {
                return Err(uncertain());
            }
            lease
                .wait_for(|state| state.branch.result.as_ref().map(|_| ()))
                .await?;
            let result = lease.transition(|d| {
                let DomainState::Branch(dn) = d.feature else {
                    return Err(uncertain());
                };
                dn.state.result.take().ok_or_else(uncertain)
            })??;
            // A preparation receipt alone is not a current source idle fence.
            let frame = lease.transition(|d| {
                d.wire
                    .frame(RpcCommand::GetState { id: None }, Duration::from_secs(12))
            })??;
            lease.exchange(frame).await?;
            let reply = take_reply(&lease)?;
            let session = lease.transition(|d| d.wire.session.clone())?;
            current_state(&reply, &session)
                .filter(|data| route::native_idle(data))
                .ok_or_else(uncertain)?;
            Ok((staging, cwd, local, result))
        }
        .await;
        let (staging, cwd, local, result) = match result {
            Ok(result) => result,
            Err(error) => return route::terminal(lease, Err(error)),
        };
        let seed = match result {
            SidePreparationResult::Ready(seed) if seed.session_id.is_some() => seed,
            SidePreparationResult::Ready(_) | SidePreparationResult::Unavailable => {
                return lease.finish(Fact::evidence(RuntimeEventKind::PreparedBranch(None)))
            }
            _ => return lease.fail(rejected("Pi did not prepare a native branch")),
        };
        lease
            .prepare_artifact(|key| async move {
                let (tx, rx) = oneshot::channel();
                local.supervise(move |mut closing| async move {
                    let mut seed = seed;
                    let artifact = match PreparedSideFile::materialize_bounded(
                        &mut seed,
                        Some(directory.clone()),
                        &staging,
                        MAX_FRAME as u64,
                    )
                    .await
                    {
                        Ok(Some(artifact)) => artifact,
                        _ => {
                            let _ = tx.send(Err(uncertain()));
                            return Err(uncertain());
                        }
                    };
                    let reference = seed.session_id.unwrap();
                    let verify = reference.clone();
                    let candidate = tokio::task::spawn_blocking(move || {
                        crate::session_index::verify_local_session(&directory, &cwd, &verify)
                    })
                    .await;
                    let Ok(Some(candidate)) = candidate else {
                        let removed = artifact.cleanup_verified().await;
                        let _ = tx.send(Err(uncertain()));
                        return removed.map_err(|_| uncertain());
                    };
                    let (offer, mut claim) = BranchOffer::new(
                        key,
                        NativeContinuation {
                            backend: BackendId::Pi,
                            resume_ref: reference,
                            source_id: candidate.id,
                        },
                    );
                    if tx.send(Ok(offer)).is_ok() {
                        let claimed = tokio::select! {
                            result = &mut claim => result.is_ok(),
                            _ = closing.wait_for(|closing| *closing) => false,
                            _ = tokio::time::sleep(Duration::from_secs(15)) => false,
                        };
                        claim.close();
                        if claimed || claim.try_recv().is_ok() {
                            artifact.commit();
                            return Ok(());
                        }
                    }
                    artifact.cleanup_verified().await.map_err(|_| uncertain())
                })?;
                rx.await.map_err(|_| uncertain())?
            })
            .await
    })
}

fn take_reply(lease: &OpLease<Pi, Branch>) -> Result<RpcRecord> {
    lease.transition(|d| {
        let DomainState::Branch(dn) = d.feature else {
            return Err(uncertain());
        };
        dn.state.reply.take().ok_or_else(uncertain)
    })?
}
