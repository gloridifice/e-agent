//! Native transcript layout. Hosts supply only projected labels and presentation state.
use super::*;
use crate::components::glyph;
use std::ops::Range;

mod clock;
pub mod compact;
mod sweep;
pub use clock::AnimationClock;
pub use sweep::Sweep;

pub const ACTIVITY_PADDING: f32 = 5.;
pub const ACTIVITY_HEIGHT: f32 = 20.;
const MARKER_WIDTH: f32 = 14.;
const MARKER_GAP: f32 = 4.;

#[derive(Clone, Copy, PartialEq)]
pub enum Block {
    Activity,
    Emphasis,
    Message,
}

impl Block {
    pub fn gap_after(self, previous: Option<Self>) -> f32 {
        match (previous, self) {
            (None, _) | (Some(Self::Activity), Self::Activity) => 0.,
            (Some(Self::Message), _) | (_, Self::Message) => 22.,
            _ => 16.,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Group {
    Files,
    Pictures,
    Single,
}

pub fn group_len<T>(items: &[T], classify: impl Fn(&T) -> Group) -> usize {
    let Some(first) = items.first() else { return 0 };
    let group = classify(first);
    if group == Group::Single {
        return 1;
    }
    1 + items[1..]
        .iter()
        .take(31)
        .take_while(|next| classify(next) == group)
        .count()
}

/// Indices of logical work rows, excluding transient progress.
pub fn folded_middle(
    work: impl DoubleEndedIterator<Item = usize> + Clone,
) -> Option<(Range<usize>, usize)> {
    const EDGE: usize = 3;
    let count = work.clone().count();
    if count <= EDGE * 2 {
        return None;
    }
    let mut indices = work;
    Some((
        indices.nth(EDGE)?..indices.rev().nth(EDGE - 1)?,
        count - EDGE * 2,
    ))
}

pub fn marker_inset(cx: &App) -> Pixels {
    let ty = crate::typography::current(cx);
    mono(cx, MARKER_WIDTH).to_pixels(ty.rem(ty.conversation)) + px(MARKER_GAP)
}

pub fn activity_icon(icon: Div, cx: &App) -> Div {
    icon.w(mono(cx, MARKER_WIDTH)).mr(px(MARKER_GAP))
}

pub fn line(indent: Pixels, cx: &App) -> Div {
    h_flex()
        .min_w_0()
        .pl(indent)
        .flex_wrap()
        .font(mono_font(cx))
        .text_size(mono(cx, 13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT))
}

pub fn working_marker(clock: &AnimationClock, cx: &App) -> Div {
    activity_icon(div().flex_none().child(clock.spinner(13., cx)), cx)
}

pub fn progress(label: impl Into<SharedString>, clock: &AnimationClock, cx: &App) -> Div {
    h_flex()
        .pl(px(ACTIVITY_PADDING))
        .font(mono_font(cx))
        .text_size(mono(cx, 13.))
        .line_height(mono(cx, ACTIVITY_HEIGHT))
        .text_color(rgb(crate::theme::colors(cx).activity_detail))
        .child(working_marker(clock, cx))
        .child(Sweep::new(true, clock, cx).text(label))
}

fn spinner_at_size(angle: f32, size: f32, cx: &App) -> Div {
    div().flex().items_center().justify_center().child(
        glyph(Glyph::LoaderCircle, size)
            .rotate(Radians(angle))
            .text_color(rgb(crate::theme::colors(cx).warning)),
    )
}

pub fn elapsed(label: String, cx: &App) -> Div {
    div()
        .flex_none()
        .ml(px(8.))
        .text_color(rgb(crate::theme::colors(cx).activity_detail))
        .child(label)
}

pub struct ActivityLabel {
    pub text: SharedString,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
}

impl ActivityLabel {
    pub fn styled(self) -> StyledText {
        let text = StyledText::new(self.text);
        if self.highlights.is_empty() {
            text
        } else {
            text.with_highlights(self.highlights)
        }
    }
}

pub fn skill_identity(
    name: &str,
    path: Option<&str>,
    colors: crate::theme::Colors,
    at: Rgba,
) -> StyledText {
    skill_label(name, path, colors, at).styled()
}

pub fn skill_label(
    name: &str,
    path: Option<&str>,
    colors: crate::theme::Colors,
    at: Rgba,
) -> ActivityLabel {
    const TAG: &str = "[skill] ";
    let foreground = |color: Rgba| HighlightStyle {
        color: Some(color.into()),
        ..Default::default()
    };
    let mut text = format!("{TAG}{name}");
    let mut spans = vec![
        (0..TAG.len(), foreground(rgb(colors.rose))),
        (TAG.len()..text.len(), foreground(rgb(colors.mist))),
    ];
    if let Some(path) = path {
        let start = text.len();
        text.push_str(" at ");
        spans.push((start..text.len(), foreground(at)));
        text.push_str(path);
    }
    ActivityLabel {
        text: text.into(),
        highlights: spans,
    }
}
