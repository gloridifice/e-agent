use super::*;
use crate::{
    shared_session::remote,
    storage::{ConversationId, RecordId, Store},
};
use e_runtime::{
    remote_resources::{Inspection, PreviewBody, PreviewSection as Section, MAX_PREVIEW_BYTES},
    tool_data::{MutationHunk, ToolPreview},
    tool_observation::{Shell, Targets, ToolCall, ToolResult},
    tool_snapshot,
};

#[tokio::test]
async fn live_inspection_follows_the_projected_occurrence_not_the_last_native_id() -> Result<()> {
    let root = tempfile::tempdir()?;
    let store = Store::open(Some(root.path().join("state"))).await?;
    let id = ConversationId::random()?;
    let lease = store
        .create(id.clone(), root.path().into(), "inspection".into())
        .await?;
    let access = ResourceAccess {
        lease,
        store: Default::default(),
    };
    let registration = Streams::default().register(1);
    let content = &registration.content;
    let emit = |sequence, fact: TimelineFact, prior: Option<String>| -> Result<_> {
        let blob = RecordId::random()?;
        tool_snapshot::write(&store.root, id.as_str(), blob.as_str(), &fact)?;
        let snapshot = ToolSnapshot {
            conversation: id.as_str().into(),
            raw_call: None,
            result: prior.as_ref().map(|_| blob.as_str().into()),
            call: prior.or_else(|| Some(blob.as_str().into())),
        };
        let record = TimelineRecord {
            sequence: None,
            surface: None,
            time_ms: None,
            source_sequences: vec![],
            fact: TimelineFact::ToolSnapshot {
                fact: Box::new(fact),
                snapshot,
            },
        };
        let event = AgentEvent::Timeline(TimelineEvent::Append(record));
        let message = Arc::new(ServerMessage::Update {
            sequence,
            update: Update::Agent(event),
        });
        content.observe(&message);
        let projected = remote::project(message, None).unwrap();
        let wire = serde_json::to_string(&*projected)?;
        for private in [blob.as_str(), "printf", "captured", "withheld"] {
            assert!(!wire.contains(private));
        }
        let ServerMessage::Update {
            update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(row))),
            ..
        } = &*projected
        else {
            anyhow::bail!("missing projected row")
        };
        Ok((
            blob.as_str().to_owned(),
            Occurrence::Timeline {
                sequence: row.sequence,
                activity: "reused".into(),
            },
        ))
    };
    let preview = async |key: &Occurrence| -> Result<_> {
        let (_, bytes) = content
            .download(&access, key, ResourceKind::Preview)
            .await?;
        assert!(bytes.len() <= MAX_PREVIEW_BYTES);
        let legacy: ToolPreview = serde_json::from_slice(&bytes)?;
        assert!(e_runtime::remote_resources::public_preview(&legacy));
        assert!(!String::from_utf8_lossy(&bytes).contains("withheld"));
        Ok(serde_json::from_slice::<PreviewBody>(&bytes)?
            .inspection
            .unwrap())
    };
    let command = || {
        ToolCall::command(Shell::Bash, Some("printf example"), None)
            .invoke("reused", ActivityState::Running)
            .fact()
    };
    let finish = |output: &str| {
        ToolResult {
            output: Some(output.into()),
            ..Default::default()
        }
        .project("reused".into(), ActivityState::Success, false)
    };
    let private_read = ToolCall::Read {
        targets: Targets::one(Some(".env.local")),
        view: false,
    }
    .invoke("reused", ActivityState::Running)
    .fact();
    let (private_call, restricted) = emit(0, private_read, None)?;
    assert!(matches!(preview(&restricted).await?, Inspection::Protected));
    let (call, first) = emit(1, command(), None)?;
    assert!(
        matches!(preview(&first).await?, Inspection::Available { sections, .. } if sections.contains(&(Section::Command, "printf example".into())) && !sections.iter().any(|(k,_)| *k == Section::Terminal))
    );
    emit(2, finish("\x1b[32mcaptured\x1b[0m\noutput"), Some(call))?;
    emit(3, finish("withheld"), Some(private_call))?;
    assert!(matches!(preview(&restricted).await?, Inspection::Protected));
    let mut seq = 4;
    for output in [
        "Authorization: Basic withheld",
        "AWS_SECRET_ACCESS_KEY=withheld",
        "pass\x1b[31mword=withheld",
        "-----BEGIN OPENSSH PRIVATE KEY-----\nwithheld",
        "{\"p\\u0061ssword\":\"withheld\"}",
        "\u{1b}]52;c;withheld\u{7}",
    ] {
        let (call, key) = emit(seq, command(), None)?;
        emit(seq + 1, finish(output), Some(call))?;
        assert!(matches!(preview(&key).await?, Inspection::Protected));
        seq += 2;
    }
    assert!(
        matches!(preview(&first).await?, Inspection::Available { sections, .. } if sections.contains(&(Section::Terminal, "captured\noutput".into())))
    );
    let (_, missing) = emit(seq, command(), None)?;
    emit(seq + 1, finish("withheld"), Some("0".repeat(32)))?;
    assert!(
        matches!(preview(&missing).await?, Inspection::Available { sections, .. } if !sections.iter().any(|(k,_)| *k == Section::Terminal))
    );
    seq += 2;
    let (call, key) = emit(seq, command(), None)?;
    emit(
        seq + 1,
        finish(&"x".repeat(MAX_PREVIEW_BYTES + 1)),
        Some(call),
    )?;
    assert!(matches!(preview(&key).await?, Inspection::Unavailable));
    let mut custom = ToolCall::custom(Some("test"), Some("lookup"), None, None)
        .invoke("reused", ActivityState::Running);
    custom.arguments = Some((r#"{"count":3}"#.into(), false));
    let (call, key) = emit(seq + 2, custom.fact(), None)?;
    let result = ToolResult {
        hunks: vec![MutationHunk {
            path: Some("file.rs".into()),
            old: Some("before".into()),
            new: Some("after".into()),
            anchor_line: Some(6),
        }],
        ..Default::default()
    };
    emit(
        seq + 3,
        result.project("reused".into(), ActivityState::Success, false),
        Some(call),
    )?;
    let Inspection::Available { sections, .. } = preview(&key).await? else {
        anyhow::bail!("missing JSON/diff")
    };
    assert!(sections.contains(&(Section::Name, "lookup".into())));
    assert!(sections.contains(&(Section::Json, r#"{"count":3}"#.into())));
    assert!(sections.iter().any(
        |(kind, text)| matches!(kind, Section::Diff { path, start: 7 } if path == "file.rs")
            && text.contains("-before\n+after")
    ));
    Ok(())
}
