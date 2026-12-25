use e_runtime::component_theme::ComponentTheme;
use std::fmt::Write;

pub(super) const INITIAL_HEIGHT: f32 = 180.;
pub(super) const MAX_HEIGHT: f32 = 640.;

pub(super) fn height_message(json: &str) -> Option<(f32, bool)> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Message {
        #[serde(rename = "type")]
        kind: String,
        height: f64,
    }
    if json.len() > 128 {
        return None;
    }
    let msg: Message = serde_json::from_str(json).ok()?;
    (msg.kind == "e:height" && msg.height.is_finite() && msg.height > 0.).then(|| {
        (
            msg.height.ceil().clamp(120., f64::from(MAX_HEIGHT)) as f32,
            msg.height > f64::from(MAX_HEIGHT),
        )
    })
}

pub(super) fn theme_css(theme: &ComponentTheme) -> String {
    let mut css = format!(":root{{color-scheme:{};", theme.color_scheme());
    for (name, color) in theme.colors.tokens() {
        let _ = write!(css, "{name}:{color};");
    }
    for (name, radius) in theme.radius.tokens() {
        let _ = write!(css, "{name}:{radius}px;");
    }
    css.push('}');
    css
}

pub(super) fn wrap(source: &str, theme: &ComponentTheme) -> String {
    // Always parse the policy and host styles before any untrusted markup.
    // The HTML parser merges explicit html/head/body tags into this document.
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';"><style id="e-theme-vars">{}</style><style id="e-theme-base">
*, *::before, *::after {{ box-sizing: border-box; }}
html {{ margin: 0; background: var(--e-panel); color: var(--e-message); font-family: system-ui, sans-serif; scrollbar-color: var(--e-activity-detail) var(--e-panel); }}
body {{ display: flow-root; margin: 0; }}
code, pre, kbd, samp {{ font-family: ui-monospace, Consolas, monospace; }}
</style><script>{}</script></head>{source}"#,
        theme_css(theme),
        HEIGHT_SCRIPT,
    )
}

const HEIGHT_SCRIPT: &str = r#"(() => {
  const post = chrome.webview.postMessage.bind(chrome.webview);
  let previous = 0, frame;
  const measure = () => {
    if (frame) return;
    frame = requestAnimationFrame(() => {
      frame = 0;
      const body = document.body;
      if (!body) return;
      const box = body.getBoundingClientRect();
      const height = Math.max(1, Math.ceil(Math.max(box.bottom + scrollY, box.top + scrollY + body.scrollHeight)));
      if (height !== previous) { previous = height; post({type: 'e:height', height}); }
    });
  };
  document.addEventListener('DOMContentLoaded', () => {
    new ResizeObserver(measure).observe(document.body);
    new MutationObserver(measure).observe(document.body, { childList: true, subtree: true, attributes: true, characterData: true });
    measure();
  }, { once: true });
  addEventListener('load', measure, { once: true });
  addEventListener('resize', measure);
})();"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bounded_height_messages_are_accepted() {
        for (payload, expected) in [
            (r#"{"type":"e:height","height":30}"#, Some((120., false))),
            (r#"{"type":"e:height","height":640}"#, Some((640., false))),
            (r#"{"type":"e:height","height":640.1}"#, Some((640., true))),
            (r#"{"type":"e:height","height":0}"#, None),
            (r#"{"type":"e:height","height":1e999}"#, None),
            (r#"{"type":"e:height","height":"180"}"#, None),
            (r#"{"type":"e:height","height":180,"action":"open"}"#, None),
            (r#"{"type":"open","height":180}"#, None),
        ] {
            assert_eq!(height_message(payload), expected);
        }
    }

    #[test]
    fn full_documents_and_fragments_follow_host_policy_and_styles() {
        let mut theme = ComponentTheme::default();
        theme.colors.panel = "#123456".into();
        for source in [
            "<p>fragment</p>",
            "<!DOCTYPE html><html><head><title>Panel</title></head><body>body</body></html>",
        ] {
            let document = wrap(source, &theme);
            let prefix = document.strip_suffix(source).unwrap();
            assert!(prefix.contains("Content-Security-Policy"));
            assert!(prefix.contains("connect-src 'none'"));
            assert!(prefix.contains("--e-panel:#123456;"));
            assert!(prefix.contains("--e-radius-lg:11px;"));
        }
    }
}
