use std::time::Instant;

use e_runtime::{session_client::RequestKey, shared_session::Action};
use e_tui::{
    display::DisplayId,
    runtime::RuntimeController,
    shell::{ShellRequest, ShellResult},
    EffectResult,
};

use super::Client;
use crate::shell_runner::ShellRunner;

#[derive(Default)]
pub(super) struct LocalShell {
    pub(super) runner: ShellRunner,
    pub(super) hold: Option<RequestKey>,
}

pub(super) struct PendingShell {
    request: ShellRequest,
    generation: u64,
    cancelled: bool,
}

impl Client {
    pub(super) fn local_shell_busy(&self) -> bool {
        self.shell.runner.is_running()
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.shell.is_some())
    }

    pub(super) async fn acquire_local_shell(
        &mut self,
        mut request: ShellRequest,
    ) -> anyhow::Result<()> {
        request.cwd = Some(self.cwd.to_string_lossy().into_owned());
        let shell = PendingShell {
            request,
            generation: self.control.generation,
            cancelled: false,
        };
        self.request_with_shell(Some(Action::AcquireLocalShell), None, Some(shell))
            .await
    }

    pub(super) fn cancel_local_shell(&mut self) {
        if let Some(shell) = self
            .pending
            .as_mut()
            .and_then(|pending| pending.shell.as_mut())
        {
            shell.cancelled = true;
        }
        self.shell.runner.cancel_active();
    }

    pub(super) fn cancel_local_shell_id(&mut self, id: &DisplayId) {
        if let Some(shell) = self
            .pending
            .as_mut()
            .and_then(|pending| pending.shell.as_mut())
            .filter(|shell| &shell.request.id == id)
        {
            shell.cancelled = true;
        }
        self.shell.runner.cancel(id);
    }

    pub(super) async fn local_shell_reply(
        &mut self,
        key: RequestKey,
        mut shell: PendingShell,
        error: Option<String>,
    ) {
        if let Some(error) = error {
            self.finish_shell_admission(shell, Some(error.clone()));
            self.error(error);
            return;
        }
        self.shell.hold = Some(key);
        let live = self.state.lock().unwrap().shell.active.as_ref() == Some(&shell.request.id);
        shell.cancelled |=
            !live || !self.control.controller || shell.generation != self.control.generation;
        if shell.cancelled {
            self.finish_shell_admission(shell, None);
            self.release_local_shell().await;
            return;
        }
        let id = shell.request.id.clone();
        if let Err(error) = self.shell.runner.start(shell.request) {
            self.complete_local_shell(EffectResult::ShellFinished {
                id,
                result: ShellResult {
                    error: Some(error),
                    ..Default::default()
                },
            })
            .await;
        }
    }

    pub(super) fn finish_shell_admission(&self, shell: PendingShell, error: Option<String>) {
        RuntimeController::apply_effect_result(
            EffectResult::ShellFinished {
                id: shell.request.id,
                result: ShellResult {
                    error,
                    cancelled: shell.cancelled,
                    ..Default::default()
                },
            },
            &self.state,
            Instant::now(),
        );
    }

    pub(super) async fn complete_local_shell(&mut self, result: EffectResult) {
        RuntimeController::apply_effect_result(result, &self.state, Instant::now());
        self.release_local_shell().await;
    }

    async fn release_local_shell(&mut self) {
        if let (Some(key), Some(subscription)) = (self.shell.hold.take(), &mut self.subscription) {
            if subscription.release_shell(&key).await.is_err() {
                self.disconnect();
            }
        }
    }
}
