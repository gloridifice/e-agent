//! Owned requests returned by synchronous frontend updates.

use std::time::Instant;

use unicode_segmentation::UnicodeSegmentation;

use crate::{
    i18n::{tr_args, Language},
    input::{PasteChipId, PasteRef, PasteSubmission},
    preview::{PreviewContent, PreviewKey, PreviewRequest, PreviewRequestId, PreviewRevision},
    Config, ThemeFile,
};

pub use e_runtime::action::*;

pub(crate) trait PromptDisplay {
    fn display_text_in(&self, language: Language, show_images: bool) -> String;
}

impl PromptDisplay for PromptInput {
    fn display_text_in(&self, language: Language, show_images: bool) -> String {
        self.parts
            .iter()
            .filter_map(|part| match part {
                PromptPart::Text(text) => Some(text.clone()),
                PromptPart::Image(image) if show_images => Some(tr_args(
                    language,
                    "composer.image",
                    &[(
                        "name",
                        image.name.as_deref().unwrap_or("clipboard.png").to_owned(),
                    )],
                )),
                PromptPart::Image(_) => None,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPaste {
    Text(String),
    ImagePath(String),
    Image(PromptImage),
}

/// Produce a single-line, grapheme-safe preview for clipboard feedback.
pub fn clipboard_preview(text: &str, limit: usize) -> (String, bool) {
    let mut graphemes = text.graphemes(true);
    let preview = graphemes
        .by_ref()
        .take(limit)
        .map(|grapheme| {
            if grapheme.chars().any(char::is_whitespace) {
                " "
            } else {
                grapheme
            }
        })
        .collect::<String>();
    (preview, graphemes.next().is_some())
}

#[derive(Debug, Clone)]
pub enum PasteEffect {
    Preview {
        chip: PasteChipId,
        reference: PasteRef,
        request: PreviewRequest,
    },
    Check(PasteSubmission),
}

impl PasteEffect {
    pub fn failed(self, error: String) -> EffectResult {
        match self {
            Self::Preview { chip, request, .. } => EffectResult::PastePreviewed {
                chip,
                request,
                result: Err(error),
            },
            Self::Check(submission) => EffectResult::PasteChecked {
                submission,
                result: Err(error),
            },
        }
    }
}

#[derive(Debug, Clone)]
pub enum EffectResult {
    TempPasteSaved(Result<String, String>),
    PastePreviewed {
        chip: PasteChipId,
        request: PreviewRequest,
        result: Result<String, String>,
    },
    PasteChecked {
        submission: PasteSubmission,
        result: Result<(), String>,
    },
    ShellFinished {
        id: crate::display::DisplayId,
        result: crate::shell::ShellResult,
    },
    LinksValidated {
        request: crate::link_copy::LinkValidationRequest,
        validations: Vec<crate::link_copy::CandidateGroupValidation>,
    },
    PathsCompleted {
        request: crate::path_completion::PathCompletionRequest,
        candidates: Vec<crate::path_completion::PathCandidate>,
    },
    ConfigPersisted(Result<(), String>),
    ConfigReloaded {
        config: Box<Config>,
        themes: Vec<ThemeFile>,
    },
    ConfigReloadFailed(String),
    ClipboardRead(Result<ClipboardPaste, String>),
    ClipboardWritten {
        lines: usize,
        preview: String,
        truncated: bool,
    },
    ClipboardFailed(String),
    HistoryQueried {
        request: crate::execution_history::HistoryQueryRequest,
        result: Result<crate::execution_history::HistoryQueryResult, String>,
    },
    PreviewResolved {
        request_id: PreviewRequestId,
        key: PreviewKey,
        revision: PreviewRevision,
        result: Result<PreviewContent, String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawPriority {
    Interactive,
    Content,
    Animation,
}

#[derive(Debug, Clone)]
pub enum UiAction {
    FileOpener(crate::file_links::FileOpenerAction),
    SaveTempPaste(String),
    PasteFile(PasteEffect),
    SavePrompt(crate::custom_prompt::CustomPrompt),
    StartShell(crate::shell::ShellRequest),
    CancelShell(crate::display::DisplayId),
    ValidateLinks(crate::link_copy::LinkValidationRequest),
    CompletePaths(crate::path_completion::PathCompletionRequest),
    Agent(AgentRequest),
    ResolvePreview(PreviewRequest),
    QueryHistory(crate::execution_history::HistoryQueryRequest),
    PersistConfig(Config),
    ReloadConfig,
    PersistSessionId(String),
    ReadClipboard,
    WriteClipboard(String),
    RequestDraw(DrawPriority),
    Quit,
    Fatal(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirtyState {
    pub interaction: bool,
    pub content: bool,
    pub animation: bool,
}

impl DirtyState {
    pub const CLEAN: Self = Self {
        interaction: false,
        content: false,
        animation: false,
    };

    pub const fn interaction() -> Self {
        Self {
            interaction: true,
            ..Self::CLEAN
        }
    }

    pub const fn content() -> Self {
        Self {
            content: true,
            ..Self::CLEAN
        }
    }

    pub const fn animation() -> Self {
        Self {
            animation: true,
            ..Self::CLEAN
        }
    }

    pub fn merge(&mut self, other: Self) {
        self.interaction |= other.interaction;
        self.content |= other.content;
        self.animation |= other.animation;
    }

    pub const fn is_clean(self) -> bool {
        !self.interaction && !self.content && !self.animation
    }
}

#[derive(Debug, Clone)]
pub struct UpdateResult {
    pub actions: Vec<UiAction>,
    pub dirty: DirtyState,
    pub next_deadline: Option<Instant>,
}

impl Default for UpdateResult {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            dirty: DirtyState::CLEAN,
            next_deadline: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_state_merges_independent_frame_classes() {
        let mut dirty = DirtyState::interaction();
        dirty.merge(DirtyState::animation());
        assert!(dirty.interaction);
        assert!(!dirty.content);
        assert!(dirty.animation);
        assert!(!dirty.is_clean());
    }

    #[test]
    fn clipboard_preview_is_grapheme_safe_single_line_and_reports_truncation() {
        assert_eq!(
            clipboard_preview("A界🙂éZ\nmore", 6),
            ("A界🙂éZ ".into(), true)
        );
        assert_eq!(clipboard_preview("short", 6), ("short".into(), false));
    }

    #[test]
    fn persist_config_action_owns_a_complete_snapshot() {
        let mut config = Config::default();
        config.theme = "ferra".into();
        let action = UiAction::PersistConfig(config.clone());
        config.theme = "dracula".into();
        assert!(matches!(
            action,
            UiAction::PersistConfig(snapshot) if snapshot.theme == "ferra"
        ));
    }
}
