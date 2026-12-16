//! Ratatui rendering: status bar, transcript, and ruled input bar.

#[cfg(test)]
use ratatui::style::Color;
use ratatui::{
    layout::{Constraint, Layout, Position},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Padding, Paragraph},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::{
    app::TuiApp,
    cache::{MessageLineRange, TranscriptRenderCache},
    command_catalog::CommandSource,
    config::{Theme, ThinkingDisplayMode},
    display::{
        ActivityKind, ActivityRow, CardRole, ContentCard, DisplayItem, DisplayTone, ThinkingNode,
        TranscriptBlock, TranscriptFormat,
    },
    input::InputState,
    input_page::{FocusId, InputPage, InputPageSession, ModelPage, ResumePage, ThemePage},
    interaction::PendingPrompt,
    mouse_selection::MouseSelection,
    projection::TranscriptNode,
    settings::SettingsState,
    transcript_layout::{truncate_activity_line, wrap_line, wrapped_rows, ProvenanceLayoutRow},
};
mod accessories;
pub mod component;
mod input;
mod layout;
mod mcp;
mod overlay;
mod pages;
pub mod pane;
pub mod region;
pub mod screen;
pub(crate) mod selection;
mod status;
mod workspace_trust;
pub use workspace_trust::WorkspaceTrustView;
mod transcript;
use pages::trim_to_width;

pub use transcript::{provenance_layout_rows, scroll_lines, scroll_page};

pub use crate::interaction::ScrollState;

/// Guard against pathological transcripts (huge snapshots).
const MAX_RENDER_LINES_PER_MSG: usize = 800;

pub use crate::app::selection_context;
pub use screen::RenderOverlays;
pub use selection::Presentation;

#[cfg(test)]
pub(crate) use layout::{bottom_area_rows, input_rows, INPUT_MAX_ROWS};

/// Width of the input bar (the content page) for a terminal of `area_width`
/// columns, mirroring the split/page policy of rendering. The runtime scroll
/// path uses the same width policy as the rendered composer.
pub fn input_bar_width(area_width: u16, state: &TuiApp) -> u16 {
    if let Some(main) = state.viewport.and_then(|view| view.main) {
        return layout::main_page_rect(main, state, false).width;
    }
    let (main, reserve_collapsed_separator) = match screen::layout(
        ratatui::layout::Rect::new(0, 0, area_width, 0),
        state.message_pane_percent(),
        state.preview_fullscreen(),
    ) {
        screen::ScreenLayout::MainOnly(main) => (main, true),
        screen::ScreenLayout::Split { main, .. } => (main, false),
        screen::ScreenLayout::PreviewOnly(_) => return area_width,
    };
    layout::main_page_rect(main, state, reserve_collapsed_separator).width
}

pub(crate) fn tips_budget(size: TerminalSize, state: &TuiApp) -> usize {
    if state
        .viewport
        .is_some_and(|view| view.resize_percent.is_some())
    {
        return 0;
    }
    let (main, collapsed) = match screen::resolved_layout(
        ratatui::layout::Rect::new(0, 0, size.width, size.height),
        state,
    ) {
        screen::ScreenLayout::MainOnly(main) => (main, true),
        screen::ScreenLayout::Split { main, .. } => (main, false),
        screen::ScreenLayout::PreviewOnly(_) => return 0,
    };
    let page = layout::main_page_rect(main, state, collapsed);
    let plan = layout::BottomLayoutPlan::new(
        page.height,
        page.width,
        state,
        &state.interaction.input,
        None,
        state.interaction.approval.as_ref(),
        state.interaction.queue.entries(),
        false,
    );
    if usize::from(page.height) < plan.bottom_stack + 1 {
        return 0;
    }
    region::composer::tips_width(
        page.width,
        &state.interaction.input,
        &state.shell.name,
        &state.config.prompt_macros,
        &state.session.delegated_tasks(),
    )
}

/// Terminal dimensions shared by the render path and the runtime scroll/input
/// path. Named fields remove the transposition hazard of threading two
/// adjacent `u16`s (height,width vs width,height) across the render→runtime
/// boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub width: u16,
    pub height: u16,
}

/// Visible transcript rows for the same bottom/accessory policy used by
/// `render`; keyboard and mouse scrolling must use this rather than the full
/// terminal height. The live approval card and pending-prompt queue are passed
/// in because the main loop may hold the InteractionModel out of AppState.
pub fn transcript_view_height(
    size: TerminalSize,
    state: &TuiApp,
    input: &InputState,
    input_page: Option<&InputPageSession>,
    approval: Option<&crate::interaction::ApprovalCard>,
    queue: &[PendingPrompt],
) -> usize {
    let plan = layout::BottomLayoutPlan::new(
        size.height,
        input_bar_width(size.width, state),
        state,
        input,
        input_page.map(pages::preferred_rows),
        approval,
        queue,
        state.session.new_conversation.is_some(),
    );
    usize::from(size.height)
        .saturating_sub(plan.bottom_stack)
        .max(1)
}

pub fn render(
    frame: &mut Frame,
    state: &mut TuiApp,
    input: &InputState,
    scroll: &mut ScrollState,
    theme: &Theme,
    overlays: RenderOverlays<'_>,
) {
    let _ = render_with_cursor(frame, state, input, scroll, theme, overlays);
}

/// Render one frame and return the hidden terminal-cursor anchor used by IME.
/// The caller owns cursor visibility; UI code must never call
/// `Frame::set_cursor_position`, because ratatui would show the hardware cursor
/// while diff cells are being written and make it jump through animated rows.
pub fn render_with_cursor(
    frame: &mut Frame,
    state: &mut TuiApp,
    input: &InputState,
    scroll: &mut ScrollState,
    theme: &Theme,
    overlays: RenderOverlays<'_>,
) -> Option<Position> {
    render_with_cursor_and_selection(
        frame,
        state,
        input,
        scroll,
        theme,
        overlays,
        &MouseSelection::default(),
        &Presentation::default(),
    )
    .cursor
}

/// Exclude graphics from a region covered by an application-composed overlay.
pub fn suppress_graphics(area: ratatui::layout::Rect) {
    crate::math_graphics::suppress(area);
}

/// Ephemeral artifacts produced by one render attempt. The runner publishes
/// `presentation` only after terminal submission succeeds.
pub struct RenderOutput {
    pub cursor: Option<Position>,
    pub presentation: Presentation,
}

#[allow(clippy::too_many_arguments)] // Explicit render inputs preserve the UI boundary.
pub fn render_with_cursor_and_selection(
    frame: &mut Frame,
    state: &mut TuiApp,
    input: &InputState,
    scroll: &mut ScrollState,
    theme: &Theme,
    overlays: RenderOverlays<'_>,
    selection: &MouseSelection,
    committed: &Presentation,
) -> RenderOutput {
    let resizing = overlays.pane_resize.is_active()
        || state
            .viewport
            .is_some_and(|view| view.resize_percent.is_some());
    let help_visible = overlays.help_visible;
    let link_hits = !help_visible && overlays.input_page.is_none() && overlays.approval.is_none();
    let review_open = overlays.approval.is_some_and(|card| card.review.is_some());
    let suppress_images =
        resizing || help_visible || review_open || state.mcp.is_some() || selection.is_dragging();
    let context = selection_context(
        state,
        overlays.input_page.as_deref(),
        overlays.approval,
        help_visible,
    );
    if !resizing && !review_open {
        if let Some(cursor) = committed.replay(frame.buffer_mut(), selection, context) {
            suppress_graphics(frame.area());
            return RenderOutput {
                cursor,
                presentation: committed.clone(),
            };
        }
    }
    let toast = (!resizing && !help_visible && !review_open)
        .then_some(overlays.toast)
        .flatten();
    state.render.selection_layout = Default::default();
    let cursor = screen::render_with_cursor(frame, state, input, scroll, theme, overlays);
    if let Some(toast) = toast {
        let area = state
            .viewport
            .and_then(|view| view.main.or(view.preview))
            .unwrap_or(frame.area());
        overlay::render_toast(frame, area, toast, theme);
    }
    if suppress_images {
        suppress_graphics(frame.area());
    }
    let pane_separator = if help_visible || review_open {
        None
    } else {
        match screen::resolved_layout(frame.area(), state) {
            screen::ScreenLayout::Split { main, .. } => Some(main.right()),
            _ => None,
        }
    };
    let presentation = Presentation::capture(
        frame.buffer_mut(),
        cursor,
        context,
        !resizing && !review_open && state.mcp.is_none(),
    )
    .with_pane_separator(pane_separator)
    .with_viewport(state.viewport)
    .with_selection_layout(frame.buffer_mut(), &state.render.selection_layout)
    .with_hits(
        frame.buffer_mut(),
        &state.render.selection_layout,
        link_hits,
    );
    selection::clear_non_copyable_markers(frame.buffer_mut());
    if !resizing
        && presentation
            .selection_frame()
            .same_geometry(committed.selection_frame())
    {
        selection::paint(committed.selection_frame(), selection, frame.buffer_mut());
    }
    RenderOutput {
        cursor,
        presentation,
    }
}

#[cfg(test)]
mod main_pane_tests;
