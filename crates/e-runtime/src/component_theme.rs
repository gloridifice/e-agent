//! Resolved semantic theme tokens for the offline HTML component guide.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

macro_rules! tokens {
    ($name:ident, $ty:ty, $prefix:literal, $($field:ident => $css:literal = $default:literal),+ $(,)?) => {
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(pub $field: $ty),+ }

        impl Default for $name {
            fn default() -> Self {
                Self { $($field: $default.to_owned()),+ }
            }
        }

        impl $name {
            pub fn tokens(&self) -> impl Iterator<Item = (&'static str, &$ty)> {
                [ $((concat!($prefix, $css), &self.$field)),+ ].into_iter()
            }
        }
    };
}

tokens!(ComponentColors, String, "--e-",
    background => "bg" = "#1B1A1D",
    panel => "panel" = "#232225",
    surface => "surface" = "#302E32",
    border => "border" = "#49444A",
    text => "text" = "#E8E5E9",
    text_secondary => "text-secondary" = "#ABA5AF",
    text_muted => "text-muted" = "#827B86",
    accent => "accent" = "#FFBC96",
    link => "link" = "#FECDB2",
    link_hover => "link-hover" = "#FFA07A",
    hover => "hover" = "#3E393F",
    active => "active" = "#484248",
    success => "success" = "#B1CF99",
    warning => "warning" = "#F5D76E",
    error => "error" = "#F28088",
    message => "message" = "#DEDADE",
    message_secondary => "message-secondary" = "#A09AA5",
    message_user => "message-user" = "#373438",
    message_user_text => "message-user-text" = "#F1EDF0",
    mist => "mist" = "#D1D1E0",
    rose => "rose" = "#F6B6C9",
    activity => "activity" = "#4D424B",
    activity_detail => "activity-detail" = "#6F5D63",
    diff_added => "diff-added" = "#AED2A2",
    diff_removed => "diff-removed" = "#EF949B",
);
tokens!(ComponentRadius, u8, "--e-radius-",
    xs => "xs" = 4u8, sm => "sm" = 6u8, md => "md" = 9u8,
    lg => "lg" = 11u8, xl => "xl" = 16u8, xxl => "xxl" = 20u8,
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentTheme {
    pub preset: String,
    pub light: bool,
    pub colors: ComponentColors,
    pub radius: ComponentRadius,
}

impl Default for ComponentTheme {
    fn default() -> Self {
        Self {
            preset: "ferra".into(),
            light: false,
            colors: ComponentColors::default(),
            radius: ComponentRadius::default(),
        }
    }
}

impl ComponentTheme {
    pub fn color_scheme(&self) -> &'static str {
        if self.light {
            "light"
        } else {
            "dark"
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !matches!(
            (self.preset.as_str(), self.light),
            ("ferra" | "dark", false) | ("light", true)
        ) {
            return Err("Invalid component theme preset or color scheme");
        }
        if self.colors.tokens().any(|(_, color)| {
            let bytes = color.as_bytes();
            bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit)
        }) {
            return Err("Component colors must be #RRGGBB");
        }
        if self.radius.tokens().any(|(_, &radius)| radius > 32) {
            return Err("Component radii must be between 0 and 32 logical pixels");
        }
        Ok(())
    }
}

pub fn render_guide(theme: &ComponentTheme) -> Value {
    json!({
        "syntax": {"opening_fence": "```html component", "closing_fence": "```", "max_utf8_bytes": 256 * 1024,
            "requirements": "Use a closed backtick or tilde fence, outside tables, with both html and component as separate case-insensitive info tokens."},
        "rendering": {"width": "full transcript content width", "height_logical_px": {"initial": 180, "min": 120, "max": 640},
            "corner_radius": "var(--e-radius-lg)", "background": "var(--e-panel)", "border": "none", "shadow": "none",
            "overflow": "The component scrolls internally if its content exceeds the maximum height."},
        "sandbox": {"allowed": ["inline HTML", "inline CSS", "inline JavaScript", "SVG", "Canvas", "data/blob images", "data fonts"],
            "blocked": ["network requests and CDNs", "local files", "navigation", "popups", "downloads", "forms", "frames", "permissions", "host APIs"]},
        "theme": {"preset": theme.preset, "color_scheme": theme.color_scheme(),
            "colors": theme.colors.tokens().map(|(name, color)| (name.to_string(), json!(color))).collect::<serde_json::Map<_, _>>(),
            "radii": theme.radius.tokens().map(|(name, radius)| (name.to_string(), json!(format!("{radius}px")))).collect::<serde_json::Map<_, _>>(),
            "roles": {"--e-panel": "transcript canvas", "--e-bg": "recessed/code surface", "--e-surface": "raised card surface",
                "--e-border": "subtle divider", "--e-text": "primary text", "--e-text-secondary": "secondary text",
                "--e-text-muted": "quiet text", "--e-accent": "selection and interaction", "--e-success": "success", "--e-warning": "warning",
                "--e-error": "error", "--e-diff-added": "added content", "--e-diff-removed": "removed content"}},
        "guidelines": ["Use var(--e-*) instead of hardcoded theme colors; they update without a reload.",
            "Use natural content height rather than 100vh. Keep the layout usable at narrow widths.",
            "Use compact spacing and semantic typography. Avoid an outer border, background or shadow unless requested.",
            "Keep the component self-contained and the rest of the reply understandable without the preview."]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_exports_validated_resolved_tokens() {
        let mut theme = ComponentTheme::default();
        theme.validate().unwrap();
        theme.colors.panel = "#0102aF".into();
        theme.radius.lg = 32;
        theme.validate().unwrap();
        let guide = render_guide(&theme);
        assert_eq!(guide["theme"]["colors"]["--e-panel"], "#0102aF");
        assert_eq!(guide["theme"]["colors"].as_object().unwrap().len(), 25);
        assert_eq!(guide["theme"]["radii"]["--e-radius-lg"], "32px");
        assert_eq!(guide["theme"]["radii"].as_object().unwrap().len(), 6);
        theme.radius.lg = 33;
        assert!(theme.validate().is_err());
        theme.radius.lg = 32;
        theme.colors.panel = "#１２３".into();
        assert!(theme.validate().is_err());
    }
}
