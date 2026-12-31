use e_runtime::shared_session::SvgPalette;
use serde_json::{json, Value};

const GUIDE: &str = "For custom diagrams and multi-series charts, write one complete SVG directly in a fenced `svg graph` block. \
    Plain `svg` shows code. No file or image generator is needed. If colors are unavailable the current client may show only source. \
    Summarize the finding in prose.\n\
    Use a viewBox about 720 units wide, 24 units of padding, sans-serif labels of 16–20 units, and generous gaps. \
    The diagram scales down to the message width. Keep labels inside the viewBox, wrap long labels with tspan, \
    avoid crossing connectors, label units and distinguish series by more than color.\n\
    Use var(--e-ROLE, #RRGGBB) in fill, stroke or stop-color attributes, replacing ROLE with a colors key and using its value as the portable fallback. \
    Prefer a transparent canvas, text for labels, text-secondary for captions, border for grid lines and accent for emphasis. \
    Reserve success, warning and error for status.\n\
    Use the SVG namespace, presentation attributes, g, path, rect, circle, ellipse, line, polyline, polygon, text, tspan, title, desc \
    and local linear/radial gradients in defs. Draw arrowheads as polygons. Use solid strokes. \
    No CSS style attributes or stylesheets, scripts, events, animation, foreignObject, filters, images, use, links, external resources or DTD. \
    Keep under 64 KiB, 1,024 XML nodes and 4,096 path segments.";

pub(crate) fn guide(palette: Option<&SvgPalette>) -> Value {
    let colors = palette.map(|p| {
        p.colors
            .iter()
            .map(|(name, rgb)| (name.clone(), json!(format!("#{rgb:06X}"))))
            .collect::<Value>()
    });
    let color = |role: &str| colors.as_ref()?.get(role)?.as_str();
    let accent = color("accent").unwrap_or("#3167CC");
    let text = color("text").unwrap_or("#243247");
    let example = format!(
        r#"```svg graph
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 72">
  <circle cx="36" cy="36" r="12" fill="var(--e-accent, {accent})"/>
  <text x="64" y="42" font-family="sans-serif" font-size="18" fill="var(--e-text, {text})">Input</text>
</svg>
```"#
    );
    json!({
        "theme": palette.map(|p| if p.light { "light" } else { "dark" }),
        "colors": colors,
        "guide": GUIDE,
        "example": example
    })
}
