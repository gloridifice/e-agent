use super::*;
use crate::storage::{
    ConversationId, NativeSession, Record, RecordContent, RecordId, RunId, Store,
};

#[tokio::test]
async fn restore_requires_the_original_authority_and_an_unchanged_head() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(Some(root.path().join("state"))).await?;
    let lease = store
        .create(
            ConversationId::random()?,
            root.path().into(),
            "parent".into(),
        )
        .await?;
    let backend = BackendId::Claude;
    let resolved = ModelSelection {
        provider: "provider".into(),
        model: "default".into(),
        reasoning_effort: None,
    };
    let prepare = async |ordinary, memory| {
        let mut prompts = crate::prompts::Inputs::default();
        prompts.memory = memory;
        Parent::prepare(
            &lease,
            backend,
            root.path(),
            None,
            Some(resolved.clone()),
            &prompts,
            ordinary,
            true,
        )
        .await
    };
    let attached = AttachedSession {
        id: "owned".into(),
        workspace: Some(root.path().to_string_lossy().into_owned()),
        status: AgentStatus::Idle,
        protocol_version: None,
        max_frame_bytes: None,
        provider: None,
        model: None,
        mode: None,
        title: None,
    };
    let native = NativeContinuation {
        backend,
        resume_ref: "opaque-profile".into(),
        source_id: attached.id.clone(),
    };
    let commit = async |parent: Parent, managed| {
        parent
            .commit(
                &lease,
                &attached,
                Some(&resolved),
                Some(native.clone()),
                None,
                context::Input::new("next", None),
                managed,
            )
            .await
    };
    let initial = Parent::prepare(
        &lease,
        backend,
        root.path(),
        None,
        None,
        &crate::prompts::Inputs::default(),
        true,
        true,
    )
    .await?;
    let (initial, _) = commit(initial, true).await?;
    let binding = initial.task_parent().0;
    let mark = lease
        .append(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(RunId::random()?),
            native_item: None,
            content: RecordContent::User {
                text: "first".into(),
            },
            attachments: vec![],
        })
        .await?;
    lease.cover_current(binding.clone()).await?;
    lease
        .publish_native_head(
            binding.clone(),
            mark,
            NativeSession {
                source_id: native.source_id.clone(),
                resume_ref: native.resume_ref.clone(),
            },
            Some([1; 32]),
        )
        .await?;

    assert!(prepare(false, false).await?.continuity().is_none());
    assert!(
        !prepare(true, true).await?.restoring(),
        "changed memory scope"
    );
    let resume = prepare(true, false).await?;
    assert_eq!(
        resume.continuity().unwrap().resume,
        Some((native.clone(), [1; 32]))
    );
    assert!(matches!(commit(resume, false).await, Err(error) if error.is::<StaleContinuation>()));
    let (restored, _) = commit(prepare(true, false).await?, true).await?;
    assert!(restored.resumed());
    assert!(!restored.has_pending_context());
    assert_eq!(restored.task_parent().0, binding);
    let mark = lease.watermark().await?;
    let resume = prepare(true, false).await?;
    lease.invalidate_native_head(binding.clone()).await?;
    assert!(matches!(commit(resume, true).await, Err(error) if error.is::<StaleContinuation>()));
    assert_eq!(lease.info().await?.active_binding, Some(binding));
    assert_eq!(lease.watermark().await?, mark);
    Ok(())
}
