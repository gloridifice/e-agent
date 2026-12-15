//! Markdown materialization over the canonical transcript.

use crate::{
    app::TuiApp,
    display::{CardRole, DisplayItem, TranscriptFormat},
    render::RenderOptions,
};

fn options(state: &TuiApp) -> RenderOptions {
    crate::render::transcript_options(&state.config, state.render.transcript_cache.width)
}

pub fn materialize_transcript(state: &mut TuiApp) {
    for id in state.render.markdown_layout.take_syntax_updates() {
        if let Some(index) = state.transcript.position(&id) {
            state.render.transcript_cache.mark_message_dirty(index);
        }
    }
    let theme = state.config.theme();
    let mut primaries = Vec::new();
    let mut render_options = options(state);
    render_options.transcript_images = render_options.show_images;
    for node in state.timeline.transcript.nodes() {
        let DisplayItem::Block(block) = &node.item else {
            continue;
        };
        if block.format != TranscriptFormat::Markdown {
            continue;
        }
        let id = &block.id;
        render_options.link_tags = if state.link_copy.owner.as_ref() == Some(id) {
            state.link_copy.links.clone()
        } else {
            Vec::new()
        };
        let primary = {
            let render = &mut state.render;
            let was_empty = render
                .markdown_layout
                .lines(id)
                .is_some_and(<[_]>::is_empty);
            let primary = render
                .markdown_layout
                .materialize(
                    id,
                    &block.content,
                    &theme,
                    &mut render.next_unit,
                    &render_options,
                    &mut render.units,
                )
                .first()
                .map(|line| line.unit);
            if !render_options.show_images && was_empty != primary.is_none() {
                render.transcript_cache.invalidate();
            }
            primary
        };
        if let Some(primary) = primary.filter(|unit| block.unit != Some(*unit)) {
            primaries.push((id.clone(), primary));
        }
    }
    for (id, primary) in primaries {
        state.transcript.set_primary_unit(&id, primary);
    }

    render_options.link_tags.clear();
    render_options.transcript_images = false;
    for node in state.timeline.transcript.nodes() {
        let DisplayItem::Card(card) = &node.item else {
            continue;
        };
        if !matches!(card.role, CardRole::User | CardRole::Attachment) {
            continue;
        }
        let (_, width) = crate::transcript_layout::user_message_geometry(
            card,
            state.render.transcript_cache.width,
        );
        render_options.content_width = Some(width);
        state
            .render
            .markdown_layout
            .materialize_card(card, &theme, &render_options);
    }
}
