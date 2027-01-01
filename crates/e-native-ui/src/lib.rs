//! Native controls and inert content renderers. Applications own resource access and navigation.
#[macro_export]
macro_rules! zone {
    ($name:literal) => {
        #[cfg(feature = "tracy")]
        let _zone = tracy_client::Client::running()
            .map(|client| client.span(tracy_client::span_location!($name), 0));
    };
}

pub mod components;
pub mod content;
pub mod theme;
pub mod typography;

use yummy_gpui::kit::*;

mod icons;
pub use icons::Glyph;
use icons::NativeIcons;
#[cfg(feature = "lucide-catalog")]
pub use icons::lucide_path;
#[cfg(feature = "lucide-catalog")]
use yummy_gpui::kit::assets::AllAssets as BundledAssets;
#[cfg(not(feature = "lucide-catalog"))]
use yummy_gpui::kit::assets::Assets as BundledAssets;

macro_rules! key_icon {
    ($name:literal, $path:literal) => {
        (concat!("keys/", $name, ".svg"), concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d=""#,
            $path, r#""/></svg>"#
        ).as_bytes())
    };
}

const NATIVE_ICONS: &[(&str, &[u8])] = &[
    key_icon!("ctrl", "M2 10.5 8 4.5 14 10.5"),
    key_icon!("alt", "M1.5 3h4l5 10h4M10 3h4.5"),
    key_icon!(
        "cmd",
        "M5.5 5.5H3.4a2.1 2.1 0 1 1 2.1-2.1v9.2a2.1 2.1 0 1 1-2.1-2.1h9.2a2.1 2.1 0 1 1-2.1 2.1V3.4a2.1 2.1 0 1 1 2.1 2.1Z"
    ),
    key_icon!("shift", "M8 1.5 1.5 8h3.6v5.5h5.8V8h3.6Z"),
    key_icon!("enter", "M14 3v7H2m4-4-4 4 4 4"),
    key_icon!("left", "M14 8H2m5-5-5 5 5 5"),
    key_icon!("right", "M2 8h12M9 3l5 5-5 5"),
    key_icon!("up", "M8 14V2M3 7l5-5 5 5"),
    key_icon!("down", "M8 2v12m-5-5 5 5 5-5"),
    (
        "temporary-session.svg",
        include_bytes!("../assets/temporary-session.svg"),
    ),
    // Monochrome marks from @lobehub/icons-static-svg 1.107.0 (assets/agents/LICENSE-LobeHub).
    ("agents/omp.svg", include_bytes!("../assets/agents/omp.svg")),
    ("agents/pi.svg", include_bytes!("../assets/agents/pi.svg")),
    ("agents/dsh.svg", include_bytes!("../assets/agents/dsh.svg")),
    (
        "agents/codex.svg",
        include_bytes!("../assets/agents/codex.svg"),
    ),
    (
        "agents/antigravity.svg",
        include_bytes!("../assets/agents/antigravity.svg"),
    ),
    (
        "agents/claude.svg",
        include_bytes!("../assets/agents/claude.svg"),
    ),
    (
        "agents/cursor.svg",
        include_bytes!("../assets/agents/cursor.svg"),
    ),
];

pub struct NativeAssets;

impl AssetSource for NativeAssets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = NATIVE_ICONS
            .iter()
            .chain(icons::CUSTOM_ICONS)
            .find(|(name, _)| *name == path)
        {
            return Ok(Some(std::borrow::Cow::Borrowed(bytes)));
        }
        match NativeIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => BundledAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut names = BundledAssets.list(path)?;
        for name in NativeIcons.list(path)? {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names.extend(
            NATIVE_ICONS
                .iter()
                .chain(icons::CUSTOM_ICONS)
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(names)
    }
}
