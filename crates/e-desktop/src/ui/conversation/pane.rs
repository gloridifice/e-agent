use e_runtime::session_diagnostics::{Owner, Phase, Scope};
use yummy_gpui::kit::*;

pub(super) fn pane(rem: Pixels, child: impl IntoElement) -> Pane {
    Pane {
        diagnostics: Owner::new(Scope::View),
        rem,
        child: child.into_any_element(),
    }
}

// Keep deferred Markdown, lists and input hit testing in the same type scale.
pub struct Pane {
    diagnostics: Owner,
    rem: Pixels,
    child: AnyElement,
}

impl Element for Pane {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let span = self.diagnostics.span(Phase::Layout);
        let layout = w.with_rem_size(Some(self.rem), |w| self.child.request_layout(w, cx));
        span.finish(true);
        (layout, ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        w.with_rem_size(Some(self.rem), |w| self.child.prepaint(w, cx));
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        w.with_rem_size(Some(self.rem), |w| self.child.paint(w, cx));
    }
}
