use crate::{
    components::{
        motion::{hover_state, scalar},
        surface::inset,
    },
    theme,
};
use yummy_gpui::kit::*;

/// One frame for the editor and all of its leading and trailing controls.
#[derive(IntoElement)]
pub struct InputSurface {
    base: Div,
    id: Option<ElementId>,
    focus: Option<FocusHandle>,
    disabled: bool,
    flat: bool,
}

impl InputSurface {
    pub(super) fn field<T: Focusable + 'static>(base: Div, state: &Entity<T>, cx: &App) -> Self {
        Self {
            base,
            id: Some(("input-surface", state.entity_id()).into()),
            focus: Some(state.focus_handle(cx)),
            disabled: false,
            flat: false,
        }
    }

    pub(crate) fn stepper(
        base: Div,
        id: ElementId,
        disabled: bool,
        w: &mut Window,
        cx: &App,
    ) -> Self {
        let focus = w.with_global_id((id.clone(), "stepper-focus").into(), |key, w| {
            w.with_element_state(key, |old: Option<FocusHandle>, _| {
                let focus = old.unwrap_or_else(|| cx.focus_handle());
                (focus.clone(), focus)
            })
        });
        Self {
            base: base.track_focus(&focus).tab_stop(false),
            id: Some((id, "stepper-frame").into()),
            focus: Some(focus),
            disabled,
            flat: true,
        }
    }

    pub(super) fn face(base: Div, disabled: bool) -> Self {
        Self {
            base,
            id: None,
            focus: None,
            disabled,
            flat: false,
        }
    }

    pub fn flat(mut self) -> Self {
        self.flat = true;
        self
    }

    pub(super) fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Styled for InputSurface {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}
impl ParentElement for InputSurface {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.base.extend(elements);
    }
}

impl RenderOnce for InputSurface {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = theme::colors(cx);
        let hover = self.id.as_ref().map(|id| hover_state(id, w));
        let focused = !self.disabled && self.focus.is_some_and(|h| h.contains_focused(w, cx));
        let (fill, edge) = if self.disabled {
            (0.04, 0.02)
        } else if matches!(hover, Some((true, _))) {
            (0.10, 0.08)
        } else {
            (0.08, 0.04)
        };
        let fill = if focused { 0.12 } else { fill };
        let (fill, edge) = if let Some(id) = &self.id {
            w.with_element_namespace(id.clone(), |w| {
                (
                    scalar("fill", fill, 150., w, cx),
                    scalar("edge", edge, 150., w, cx),
                )
            })
        } else {
            (fill, edge)
        };
        let mut frame = self.base.bg(rgb(c.text).opacity(fill));
        if !self.flat || focused {
            frame = frame.shadow(vec![inset(rgb(c.text).opacity(edge))]);
        }
        match (self.id, hover) {
            (Some(id), Some((_, listen))) => frame.id(id).on_hover(listen).into_any_element(),
            _ => frame.into_any_element(),
        }
    }
}
