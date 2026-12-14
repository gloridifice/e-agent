use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use e_tui::{
    file_links::FileOpenerAction,
    input::InputState,
    link_copy::{CandidateGroupValidation, LinkValidationRequest},
    path_completion::{PathCandidate, PathCompletionRequest},
    runtime::UiActionPorts,
    ClipboardPaste, Config, FrontendKind, PreviewContent, PreviewRequest, ThemeFile,
};

use crate::{
    dsh, effects,
    file_opener::{Request, Worker},
    frontend_config as config, path_completion,
};

pub(super) struct PrivatePorts {
    pub(super) frontend: FrontendKind,
    pub(super) root: PathBuf,
    pub(super) conversation: String,
    pub(super) cwd: PathBuf,
}

async fn resolve_tool_snapshot(
    root: PathBuf,
    snapshot: e_tui::runtime::state::ToolSnapshot,
    conversation: String,
    cwd: PathBuf,
) -> Result<PreviewContent, String> {
    if snapshot.conversation != conversation {
        return Err("tool snapshot belongs to another conversation".into());
    }
    tokio::task::spawn_blocking(move || {
        let facts = snapshot
            .load(&root, &conversation)
            .map_err(|error| format!("load tool snapshot: {error}"))?;
        let cwd = cwd.to_string_lossy();
        e_tui::runtime::state::tool_snapshot_preview(&facts, Some(&cwd))
    })
    .await
    .map_err(|error| format!("load tool snapshot: {error}"))?
}

pub(super) fn load_config() -> (Config, Vec<ThemeFile>) {
    let mut config = config::load();
    let themes = effects::load_themes(&config::themes_dir());
    config.resolved_theme = e_tui::theme::resolve(&config.theme, &themes);
    (config, themes)
}

pub(super) fn refresh_input_config(input: &mut InputState, config: &Config) {
    input.language = config.language;
    input.key_mapping = config.key_mapping.clone();
    input.paste_placeholder_chars = config.paste_placeholder_chars;
    input.history_limit = config.history_limit.max(1);
}

impl UiActionPorts for PrivatePorts {
    async fn save_temp_paste(&mut self, text: String) -> Result<String, String> {
        crate::composer_artifacts::save_temp_paste(text).await
    }

    async fn validate_links(
        &mut self,
        request: &LinkValidationRequest,
    ) -> Vec<CandidateGroupValidation> {
        let validate = if self.frontend == FrontendKind::Dsh {
            dsh::path_completion::validate_links
        } else {
            path_completion::validate_links
        };
        let request = request.clone();
        tokio::task::spawn_blocking(move || validate(&request))
            .await
            .unwrap_or_default()
    }

    async fn complete_paths(&mut self, request: &PathCompletionRequest) -> Vec<PathCandidate> {
        let complete = if self.frontend == FrontendKind::Dsh {
            dsh::path_completion::complete
        } else {
            path_completion::complete
        };
        let request = request.clone();
        tokio::task::spawn_blocking(move || complete(&request))
            .await
            .unwrap_or_default()
    }

    async fn resolve_preview(&mut self, request: PreviewRequest) -> Result<PreviewContent, String> {
        if let Some(snapshot) = e_tui::runtime::state::parse_tool_snapshot_preview_key(&request.key)
        {
            return resolve_tool_snapshot(
                self.root.clone(),
                snapshot,
                self.conversation.clone(),
                self.cwd.clone(),
            )
            .await;
        }
        if self.frontend == FrontendKind::Dsh {
            dsh::preview_resolver::resolve(request).await
        } else {
            effects::resolve_preview(request).await
        }
    }

    fn load_config(&mut self) -> Result<(Config, Vec<ThemeFile>), String> {
        Ok(load_config())
    }

    fn persist_config(&mut self, config: &Config) -> Result<(), String> {
        config::save(config, self.frontend)
    }

    fn persist_session_id(&mut self, _: String) {}

    fn read_clipboard(&mut self) -> Result<ClipboardPaste, String> {
        // Use a local PNG path, not a native image attachment, for text-only IPC.
        effects::read_clipboard()
    }

    fn write_clipboard(&mut self, text: String) -> Result<(), String> {
        effects::write_clipboard(text)
    }

    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Default)]
pub(super) struct FileOpener {
    worker: Option<Worker>,
    pending: bool,
}

impl FileOpener {
    pub(super) fn open(
        &mut self,
        action: FileOpenerAction,
        config: &Config,
        workspace: &Path,
    ) -> Result<(), String> {
        let FileOpenerAction::Open { destination, cwd } = action else {
            return Err("Close editor panes from Herdr; e does not close them".into());
        };
        if self.pending {
            return Err("File opener is busy; try again shortly".into());
        }
        if self.worker.is_none() {
            self.worker =
                Some(Worker::start().map_err(|error| format!("Start file opener: {error}"))?);
        }
        let request = Request {
            destination,
            cwd: if cwd.is_empty() {
                workspace.to_owned()
            } else {
                cwd.into()
            },
            config: config.file_opener.clone(),
        };
        if !self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.request(request))
        {
            self.worker = None;
            return Err("File opener worker is unavailable".into());
        }
        self.pending = true;
        Ok(())
    }

    pub(super) async fn finish(&mut self) -> Result<(), String> {
        let Some(worker) = self.worker.as_mut().filter(|_| self.pending) else {
            return std::future::pending().await;
        };
        let completion = worker.next().await;
        self.pending = false;
        match completion {
            Some(result) => result.map_err(|error| format!("File opener: {error:#}")),
            None => {
                self.worker = None;
                Err("File opener worker stopped".into())
            }
        }
    }
}
