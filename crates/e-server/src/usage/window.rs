use chrono::{DateTime, Utc};

#[derive(Debug, Clone)]
pub struct Window {
    pub group: String,
    pub minutes: u32,
    pub remaining: u8,
    pub resets_at: Option<DateTime<Utc>>,
}

impl Window {
    pub(crate) fn new(
        group: &str,
        minutes: u32,
        remaining: f64,
        resets_at: Option<DateTime<Utc>>,
    ) -> Option<Self> {
        if !(0.0..=100.0).contains(&remaining)
            || minutes == 0
            || group.len() > 96
            || group.contains(char::is_control)
        {
            return None;
        }
        Some(Self {
            group: group.into(),
            minutes,
            remaining: remaining.round() as u8,
            resets_at: resets_at.filter(|t| t.timestamp() > 0),
        })
    }
}
