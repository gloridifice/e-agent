//! Bounded conversation projection for native clients. One [`Transcript`] per
//! subscription; it does not issue requests, schedule work or confer control.
//!
//! For a visitor snapshot use [`Transcript::remote`], then `history(page.entries,
//! page.before.is_some())`, set `restoring`, feed snapshot timeline records via
//! `append`, call `submissions` and `finish_restore`. On a validated continuation
//! (no page) keep the projector and set `replay_possible` again. Clear it on a
//! private reply. Feed live timeline appends, submission echoes, queue updates,
//! binding changes and older pages before committing the session delivery.
//!
//! Send `publish(Vec::new(), false)` batches in order to one [`Index`] and
//! `Vec<Item>`. On [`Applied::Resync`] return `publish(Vec::new(), true)` from
//! that same view, never a network write. Resolve delayed effects with
//! [`Index::current`]. Request Preview only through the owning subscription
//! using `ToolDetail::remote`; decode authorized bytes with [`remote_preview`].
//! Use [`PendingWrite::track`] even for uploaded prompts; a missing reply is
//! uncertain and must never cause automatic resubmission.

mod model;
mod project;
pub mod status;
mod tool;
pub mod transcript;

pub use e_runtime::session_client::PendingWrite;
pub use model::*;
pub use project::{snapshot_detail, Transcript};
pub use tool::remote_preview;
pub use transcript::{Applied, Batch, Index, Source, Stamp};

pub type Translate = fn(&'static str, &'static str) -> &'static str;

/// Shell hooks, evaluated on the projection worker. No path is opened here.
#[derive(Clone, Copy)]
pub struct Presentation {
    pub translate: Translate,
    pub session_failure: fn(&str) -> std::borrow::Cow<'_, str>,
    pub completion_time: fn() -> Option<String>,
    pub image_path: fn(&str) -> bool,
}

impl Default for Presentation {
    fn default() -> Self {
        Self {
            translate: |_, en| en,
            session_failure: |message| message.into(),
            completion_time: || None,
            image_path: |_| false,
        }
    }
}
