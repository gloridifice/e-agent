//! Independently owned Pi transport and protocol state for one live conversation.

use super::{
    adapter::PiAdapter,
    process::{PiLaunchOptions, PiProcess},
    side::SideSessionControl,
};

pub struct PiSessionRuntime {
    pub process: PiProcess,
    pub adapter: PiAdapter,
    pub side: SideSessionControl,
}

impl PiSessionRuntime {
    pub async fn spawn(
        launch: &PiLaunchOptions,
        compaction_path: Option<std::path::PathBuf>,
    ) -> anyhow::Result<Self> {
        let mut adapter = PiAdapter::new(
            &launch.cwd,
            launch
                .session_dir
                .clone()
                .unwrap_or_else(|| super::session_index::project_session_root(&launch.cwd)),
        );
        if let Some(path) = compaction_path {
            adapter = adapter.with_compaction_model_path(path);
        }
        adapter.shared_extension_ui = launch.shared_extension_ui;
        let process = PiProcess::spawn(launch).await?;
        Ok(Self {
            process,
            adapter,
            side: SideSessionControl::default(),
        })
    }

    pub fn cancel_side(&mut self) -> super::adapter::AdapterOutput {
        use e_runtime::{agent::InteractionEvent, AgentEvent, AgentRequest};
        let Some((command, chooser)) = self.side.cancel() else {
            return Default::default();
        };
        let mut output = if let Some(request_id) = chooser {
            let mut output = self.adapter.request(AgentRequest::CancelQuestions {
                request_id: request_id.clone(),
            });
            output.events.push(AgentEvent::Interaction(
                InteractionEvent::QuestionResolved {
                    request_id,
                    outcome: "cancelled".into(),
                },
            ));
            output
        } else {
            Default::default()
        };
        output.commands.push(command);
        output
    }

    pub fn prepare_side(
        &mut self,
        kind: e_runtime::side::SideSessionKind,
        now: std::time::Instant,
    ) -> Result<super::protocol::RpcCommand, String> {
        if !self.adapter.side_sessions_available() {
            return Err("The current Pi runtime does not support side session preparation".into());
        }
        self.side.begin(self.adapter.native_session_id(), kind, now)
    }
}
