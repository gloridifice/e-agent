use super::*;
use crate::visitor::RemoteWorkspace;
use e_runtime::{
    agent::{ActivityState, TimelineEvent, TimelineFact},
    remote_resources::{Inspection, PreviewBody, PreviewSection},
    session_client::SessionClient,
    shared_session::{Route, Update},
    tool_data::ToolPreviewPrimary,
    AgentEvent,
};
use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};

// The service reads process-wide configuration. Run the whole scenario in a private
// child so other tests can neither launch this peer nor supply a real Pi executable.
pub(super) fn run_isolated() -> Result<bool> {
    if let Some(root) = env::var_os("E_CLIENT_FIXTURE_ROOT") {
        let peer = std::path::Path::new(&root).join("pi");
        assert_eq!(env::var_os("EAGENT_PI_EXECUTABLE"), Some(peer.into()));
        assert_eq!(env::var_os("EAGENT_CONFIG_DIR"), Some(root));
        return Ok(false);
    }
    let root = tempfile::tempdir()?;
    let peer = root.path().join("pi");
    fs::write(&peer, include_bytes!("pi.py"))?;
    fs::set_permissions(&peer, fs::Permissions::from_mode(0o700))?;
    let thread = std::thread::current();
    let status = Command::new(env::current_exe()?)
        .args([
            "--exact",
            thread.name().context("missing test name")?,
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", root.path())
        .env("TMPDIR", env::temp_dir())
        .env("PATH", "/usr/bin:/bin")
        .env("EAGENT_CONFIG_DIR", root.path())
        .env("EAGENT_PI_EXECUTABLE", peer)
        .env("E_CLIENT_FIXTURE_ROOT", root.path())
        .status()?;
    assert!(status.success());
    // Includes any worker restarted during remount or remembered return.
    assert_eq!(
        fs::read_to_string(root.path().join("wire"))?,
        "fixture/sample: inspect once\nabort\n"
    );
    Ok(true)
}

pub(super) async fn seed_catalog(endpoint: &Endpoint) -> Result<()> {
    let store = e_server::storage::Store::open(Some(endpoint.state_dir().into())).await?;
    let providers: Vec<_> = serde_json::from_str(
        r#"[{"id":"fixture","name":"Fixture","models":[{"id":"sample","name":"Sample"}]}]"#,
    )?;
    store
        .save_detached_model_catalog(BackendId::Pi, &providers)
        .await?;
    Ok(())
}

// The correlated reply and the visible effect may arrive in either order.
async fn act_until(
    client: &mut SessionClient,
    action: Action,
    mut observed: impl FnMut(u64, TimelineFact) -> bool,
) -> Result<()> {
    let request = client.request(Intent::Act(action)).await.unwrap();
    let mut acknowledged = false;
    let mut seen = false;
    while !acknowledged || !seen {
        let delivery = client.next().await?;
        client.commit(delivery.token)?;
        match delivery.message {
            ServerMessage::Reply { error, .. } if delivery.request.as_ref() == Some(&request) => {
                assert_eq!(error, None);
                acknowledged = true;
            }
            ServerMessage::Update {
                sequence,
                update: Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))),
            } => seen |= observed(sequence, record.fact),
            ServerMessage::Update {
                update: Update::Failure(message),
                ..
            }
            | ServerMessage::Error { message } => bail!(message),
            _ => (),
        }
    }
    Ok(())
}

pub(super) async fn turn(
    workspace: &RemoteWorkspace,
    client: &mut SessionClient,
    route: Route,
) -> Result<()> {
    let submit = Action::Submit {
        text: "inspect once".into(),
        route,
        delivery: PromptDelivery::AfterTurn,
    };
    let mut streamed = String::new();
    let mut call = None;
    act_until(client, submit, |sequence, fact| {
        match fact {
            TimelineFact::AssistantChunk { text, .. } => streamed.push_str(&text),
            TimelineFact::ToolCall(tool) => {
                assert!(tool.preview.is_none());
                call = Some((sequence, tool.id));
            }
            TimelineFact::ToolResult {
                activity_id,
                state,
                output,
                ..
            } => {
                assert_eq!(state, ActivityState::Success);
                assert!(output.is_empty());
                assert_eq!(
                    call.as_ref().expect("missing projected call").1,
                    activity_id
                );
                return true;
            }
            TimelineFact::TurnEnd { .. } => panic!("turn ended before stop"),
            _ => (),
        }
        false
    })
    .await?;
    assert_eq!(streamed, "checking workspace");
    let (sequence, activity) = call.unwrap();
    let occurrence = |activity| Occurrence::Timeline {
        sequence: Some(sequence),
        activity,
    };
    assert!(workspace
        .resource(client, occurrence("unseen".into()), ResourceKind::Preview)
        .await
        .is_err());
    let (_, bytes) = workspace
        .resource(client, occurrence(activity), ResourceKind::Preview)
        .await?;
    let body: PreviewBody = serde_json::from_slice(&bytes)?;
    assert!(
        matches!(body.preview.primary, ToolPreviewPrimary::Command {command, ..} if command == "echo sample")
    );
    let Some(Inspection::Available { sections, .. }) = body.inspection else {
        bail!("no inspection")
    };
    assert!(
        sections
            .iter()
            .any(|(kind, text)| *kind == PreviewSection::Terminal && text == "sample output"),
        "{sections:?}"
    );

    act_until(client, Action::StopAll, |_, fact| {
        let TimelineFact::TurnEnd { reason, .. } = fact else {
            return false;
        };
        assert_eq!(reason.as_deref(), Some("aborted"));
        true
    })
    .await
}
