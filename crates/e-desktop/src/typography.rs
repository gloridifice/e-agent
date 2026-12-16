use e_runtime::session_diagnostics::{Owner, Phase, Scope};
use serde::{Deserialize, Serialize};
use yummy_gpui::kit::{component::theme::Theme, *};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Typography {
    pub regular: String,
    pub mono: String,
    pub regular_fallback: Option<String>,
    pub mono_fallback: Option<String>,
    pub regular_px: u16,
    pub mono_px: u16,
    pub global: u16,
    pub conversation: u16,
    pub preview: u16,
    pub code_block: u16,
}

const DEFAULT_REGULAR: &str = "Inter";
const DEFAULT_MONO: &str = "JetBrains Mono";

pub fn register_fonts(cx: &App) -> anyhow::Result<()> {
    use std::borrow::Cow;
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf")),
    ])
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            regular: DEFAULT_REGULAR.into(),
            mono: DEFAULT_MONO.into(),
            regular_fallback: None,
            mono_fallback: None,
            regular_px: 15,
            mono_px: 13,
            global: 100,
            conversation: 100,
            preview: 100,
            code_block: 100,
        }
    }
}

struct Resolved {
    settings: Typography,
    regular: Font,
    mono: Font,
}
impl Global for Resolved {}

pub fn current(cx: &App) -> &Typography {
    &cx.global::<Resolved>().settings
}

fn resolve(primary: &str, fallback: &Option<String>) -> Font {
    let mut face = font(primary.to_owned());
    // An explicit empty list prevents monospace from inheriting the prose fallback.
    face.fallbacks = Some(FontFallbacks::from_fonts(
        fallback
            .iter()
            .filter(|name| name.as_str() != primary)
            .cloned()
            .collect(),
    ));
    face
}

impl Typography {
    pub const FONT_SIZE: std::ops::RangeInclusive<u16> = 10..=24;
    pub const ZOOM: std::ops::RangeInclusive<u16> = 75..=200;

    pub fn install(mut self, fonts: &[String], cx: &mut App) {
        let defaults = Self::default();
        if !fonts.contains(&self.regular) {
            self.regular = defaults.regular;
        }
        if !fonts.contains(&self.mono) {
            self.mono = defaults.mono;
        }
        self.regular_fallback = self.regular_fallback.filter(|name| fonts.contains(name));
        self.mono_fallback = self.mono_fallback.filter(|name| fonts.contains(name));
        self.apply(cx);
    }

    pub fn apply(mut self, cx: &mut App) {
        for size in [&mut self.regular_px, &mut self.mono_px] {
            *size = (*size).clamp(*Self::FONT_SIZE.start(), *Self::FONT_SIZE.end());
        }
        for zoom in [
            &mut self.global,
            &mut self.conversation,
            &mut self.preview,
            &mut self.code_block,
        ] {
            *zoom = (*zoom).clamp(*Self::ZOOM.start(), *Self::ZOOM.end());
        }
        Theme::update(cx, |t| self.set_theme(t));
        cx.set_global(Resolved {
            regular: resolve(&self.regular, &self.regular_fallback),
            mono: resolve(&self.mono, &self.mono_fallback),
            settings: self,
        });
        crate::theme::invalidate_markdown_style(cx);
    }

    pub fn set_theme(&self, theme: &mut Theme) {
        theme.font_family = self.regular.clone().into();
        theme.mono_font_family = self.mono.clone().into();
        theme.font_size = self.rem(100);
        theme.mono_font_size = px(self.mono_px as f32 * self.global as f32 / 100.);
    }

    pub fn rem(&self, pane: u16) -> Pixels {
        px(16. * self.regular_px as f32 / 15. * self.global as f32 * pane as f32 / 10000.)
    }

    pub fn pane(&self, percent: u16, child: impl IntoElement) -> Pane {
        Pane {
            diagnostics: Owner::new(Scope::View),
            rem: self.rem(percent),
            child: child.into_any_element(),
        }
    }
}

/// Design sizes are in pixels at the default 16 px root em.
pub fn text(size: f32) -> Rems {
    rems(size / 16.)
}

pub fn mono(cx: &App, size: f32) -> Rems {
    let t = current(cx);
    text(size * (t.mono_px as f32 / 13.) / (t.regular_px as f32 / 15.))
}

pub fn code_size(cx: &App, size: f32) -> Rems {
    mono(cx, size * current(cx).code_block as f32 / 100.)
}

pub fn regular_font(cx: &App) -> Font {
    cx.global::<Resolved>().regular.clone()
}

pub fn mono_font(cx: &App) -> Font {
    cx.global::<Resolved>().mono.clone()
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
