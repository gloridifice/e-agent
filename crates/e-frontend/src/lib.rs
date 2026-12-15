pub mod command;
pub mod composer;
pub mod json;
pub mod key_mapping;
pub mod syntax;
pub mod terminal;

pub fn context_label(percent: Option<u64>, window: u64) -> String {
    let capacity = match window {
        0..=999 => window.to_string(),
        1_000..=9_999 => format!("{:.1}k", window as f64 / 1_000.0),
        10_000..=999_999 => format!("{}k", window.saturating_add(500) / 1_000),
        1_000_000..=9_999_999 => format!("{:.1}M", window as f64 / 1_000_000.0),
        _ => format!("{}M", window.saturating_add(500_000) / 1_000_000),
    };
    let percent = percent.map_or_else(|| "?".into(), |value| value.to_string());
    format!("{percent}%/{capacity}")
}
