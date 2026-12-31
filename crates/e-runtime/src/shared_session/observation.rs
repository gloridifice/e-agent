use serde::{Deserialize, Serialize};

use crate::{agent::SessionEvent, AgentEvent};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationReason {
    Compatibility,
    InvalidRecord,
    OversizedRecord,
    UnsupportedRequest,
    Projection,
    Preview,
    Storage,
    Capacity,
    MissingEvidence,
}

/// Latest service-owned display state, never a delivery receipt or a control grant.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ObservationStatus {
    #[default]
    #[serde(skip)]
    Clear,
    Degraded {
        reason: ObservationReason,
        count: u32,
    },
    Reconnecting {
        attempt: u8,
        max: u8,
    },
    Restored {
        omitted: u32,
    },
    Stopped,
    CleanupUnverified,
}

impl ObservationStatus {
    pub const KEY: &'static str = "e.session-observation";
    pub const MAX_ATTEMPTS: u8 = 3;
    const MAX_BYTES: usize = 128;

    /// Preview loss is a timeline event, not a replacement for sticky link health.
    pub fn is_preview_omission(self) -> bool {
        matches!(
            self,
            Self::Degraded {
                reason: ObservationReason::Preview,
                ..
            }
        )
    }

    pub fn event(self) -> AgentEvent {
        let text = (self != Self::Clear)
            .then(|| serde_json::to_string(&self).expect("fixed observation status"));
        AgentEvent::Session(SessionEvent::ExtensionStatus {
            key: Self::KEY.into(),
            text,
        })
    }

    /// Only an absent payload clears the previous notice. Ignore unknown encodings.
    pub fn from_status(text: Option<&str>) -> Option<Self> {
        let Some(text) = text else {
            return Some(Self::Clear);
        };
        if text.len() > Self::MAX_BYTES {
            return None;
        }
        match serde_json::from_str(text).ok()? {
            Self::Degraded { count: 0, .. } => None,
            Self::Reconnecting { attempt, max }
                if max != Self::MAX_ATTEMPTS || !(1..=max).contains(&attempt) =>
            {
                None
            }
            status => Some(status),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_status_rejects_untrusted_details_and_invalid_attempts() {
        for text in [
            r#"{"degraded":{"reason":"storage","count":1,"detail":"secret"}}"#,
            r#"{"degraded":{"reason":"secret","count":1}}"#,
            r#"{"degraded":{"reason":"storage","count":0}}"#,
            r#"{"reconnecting":{"attempt":0,"max":3}}"#,
            r#"{"reconnecting":{"attempt":4,"max":3}}"#,
            r#"{"reconnecting":{"attempt":3,"max":4}}"#,
            r#""clear""#,
            &format!("{:128}\"stopped\"", ""),
        ] {
            assert_eq!(ObservationStatus::from_status(Some(text)), None);
        }
        for status in [
            ObservationStatus::Clear,
            ObservationStatus::Degraded {
                reason: ObservationReason::UnsupportedRequest,
                count: u32::MAX,
            },
            ObservationStatus::Reconnecting { attempt: 3, max: 3 },
            ObservationStatus::Restored { omitted: u32::MAX },
            ObservationStatus::Stopped,
            ObservationStatus::CleanupUnverified,
        ] {
            let AgentEvent::Session(SessionEvent::ExtensionStatus { key, text }) = status.event()
            else {
                panic!()
            };
            assert_ne!(key, super::super::RecoveryState::KEY);
            assert_eq!(
                ObservationStatus::from_status(text.as_deref()),
                Some(status)
            );
        }
    }
}
