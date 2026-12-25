//! Normalized agent-event classification and surface ownership.

use std::collections::{HashMap, HashSet};

use crate::{
    agent::tool::ToolItem,
    display::{DisplayId, DisplayItem},
    preview::PreviewRef,
};

pub mod activity;
pub mod assistant;
pub mod command;
pub(crate) mod identity;
pub mod lifecycle;
pub mod retry;
mod store;
mod surface;
pub mod tool;
pub mod workflow;

pub use activity::{
    ActivityMutation, PendingActivityEnrichment, PendingActivityResult, PendingToolResult,
};
pub use store::{TranscriptNode, TranscriptStore};
pub use surface::is_surface_node;

#[derive(Debug, Clone, PartialEq)]
pub enum ProjectionEffect {
    Reduce {
        insert_at: Option<usize>,
    },
    SurfaceMutation {
        remove_indices: Vec<usize>,
        insert_at: Option<usize>,
    },
    Display(DisplayItem),
    PageState(PageStateEffect),
    AccessoryState(AccessoryStateEffect),
    CompatibilityError(String),
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageStateEffect {
    Title(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessoryStateEffect {
    Todo(Vec<(String, String)>),
    ClearTodo,
}

/// Canonical owner for normalized timeline projection and transcript storage.
///
/// The legacy executable may temporarily forward through this value, but it
/// must not retain a second transcript or projection state.
#[derive(Debug, Default)]
pub struct TimelineModel {
    pub transcript: TranscriptStore,
    pub projector: EventProjector,
    pub(crate) identity: Option<identity::Identity>,
    /// Current whole-list todo projection rendered as an input accessory.
    pub todos: Vec<(String, String)>,
    pub goal: Option<String>,
    pub plan_mode: Option<String>,
    pub session_state_events: HashSet<String>,
    pub next_thinking_id: u64,
    pub next_local_display_id: u64,
    pub extension_statuses: HashMap<String, DisplayId>,
    pub pending_transcript_insert: Option<usize>,
    pub pending_submissions: Vec<DisplayId>,
    /// Stable display ids already present in the newer page while older
    /// history is replayed.
    pub replay_newer_display_ids: HashSet<DisplayId>,
    pub replaying: bool,
    /// Adapter-provided specialized Preview annotations keyed by canonical
    /// display ownership. Unannotated nodes use complete-source fallback.
    pub preview_refs: HashMap<DisplayId, PreviewRef>,
    pub tool_items: HashMap<DisplayId, Vec<ToolItem>>,
}

#[derive(Debug, Default)]
pub struct EventProjector {
    next_notice: u64,
    pub shadowed_surface_seqs: HashSet<u64>,
    pub surface_order: Vec<u64>,
    pub surface_owners: HashMap<u64, usize>,
    pub pending_surface_insert_at: Option<usize>,
    pub tool_calls: HashMap<String, DisplayId>,
    /// Adapter-provided structured preview seed keyed by call id, retained so a
    /// result can enrich the same target instead of replacing it.
    pub tool_preview_seeds: HashMap<String, crate::preview::ToolPreview>,
    pub commands: HashMap<String, DisplayId>,
    pub compactions: HashMap<String, DisplayId>,
    pub nested_calls: HashMap<String, DisplayId>,
    pub workflows: HashMap<String, DisplayId>,
    pub tool_family: tool::ToolProjectionState,
    pub pending_tool_results: HashMap<String, PendingToolResult>,
    pub pending_activity_results: HashMap<DisplayId, PendingActivityResult>,
    pub pending_activity_enrichments: HashMap<DisplayId, PendingActivityEnrichment>,
}

#[cfg(test)]
mod tests {
    use crate::agent::timeline::{SurfaceOperation, TimelineFact, TimelineRecord};

    use super::*;

    fn record(
        sequence: u64,
        surface: Option<SurfaceOperation>,
        fact: TimelineFact,
    ) -> TimelineRecord {
        TimelineRecord {
            sequence: Some(sequence),
            time_ms: Some(sequence * 10),
            surface,
            source_sequences: Vec::new(),
            fact,
        }
    }

    #[test]
    fn replacement_uses_canonical_surface_owners() {
        let mut projector = EventProjector::default();
        for (sequence, index) in [(2, 0), (3, 1), (7, 2), (9, 3)] {
            projector.record_surface_owner(sequence, index, false);
        }
        let replacement = record(
            14,
            Some(SurfaceOperation::Replace { start: 2, end: 9 }),
            TimelineFact::UserMessage {
                text: "summary".into(),
                source_kind: None,
                content: Vec::new(),
                source: Default::default(),
            },
        );
        assert!(matches!(
            projector.effects(&replacement).as_slice(),
            [ProjectionEffect::SurfaceMutation { remove_indices, insert_at: Some(0) }, ProjectionEffect::Reduce { insert_at: Some(0) }]
                if remove_indices == &[0, 1, 2, 3]
        ));
        assert!(projector.is_shadowed(3));
    }

    #[test]
    fn readable_custom_summaries_are_subdued_transcript_notices() {
        use crate::display::{DisplayTone, TranscriptBlock, TranscriptFormat};
        let mut projector = EventProjector::default();
        let notice = |summary: Option<&str>, surface| {
            let mut event = record(
                1,
                surface,
                TimelineFact::Custom {
                    namespace: "future".into(),
                    kind: Some("event".into()),
                    summary: summary.map(str::to_owned),
                },
            );
            event.sequence = None;
            event
        };
        let mut ids = Vec::new();
        for surface in [None, Some(SurfaceOperation::Append)] {
            let effects = projector.effects(&notice(Some("Extension ready"), surface.clone()));
            let [ProjectionEffect::Display(DisplayItem::Block(TranscriptBlock {
                id,
                content,
                copy_source,
                tone: DisplayTone::Dim,
                format: TranscriptFormat::CenteredNotice,
                streaming: false,
                ..
            }))] = effects.as_slice()
            else {
                panic!("Expected a neutral transcript notice: {effects:?}");
            };
            assert_eq!(content, "Extension ready");
            assert_eq!(copy_source, content);
            ids.push(id.clone());
            assert_eq!(
                projector.effects(&notice(Some(" \n\t"), surface)),
                vec![ProjectionEffect::Ignore]
            );
        }
        assert_ne!(ids[0], ids[1]);
        assert_eq!(
            projector.effects(&notice(None, None)),
            vec![ProjectionEffect::Ignore]
        );
    }

    #[test]
    fn custom_append_is_bounded_and_custom_replace_is_rejected() {
        let custom = TimelineFact::Custom {
            namespace: "future".into(),
            kind: Some("event".into()),
            summary: None,
        };
        let mut projector = EventProjector::default();
        assert!(matches!(
            projector.effects(&record(1, Some(SurfaceOperation::Append), custom.clone()))[0],
            ProjectionEffect::Display(_)
        ));
        assert!(matches!(
            projector.effects(&record(
                2,
                Some(SurfaceOperation::Replace { start: 1, end: 1 }),
                custom,
            ))[0],
            ProjectionEffect::CompatibilityError(_)
        ));
    }
}
