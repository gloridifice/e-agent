use crate::{i18n::tr, port::ToolDetail};
use e_client::conversation::{self, Presentation};
use e_runtime::agent::TimelineFact;

pub(super) fn presentation() -> Presentation {
    Presentation {
        translate: tr,
        session_failure: crate::i18n::session_failure,
        completion_time,
        image_path: |path| {
            image::ImageFormat::from_path(path).is_ok_and(crate::attachments::image_format)
        },
    }
}

pub(crate) fn completion_time(unix_ms: u64) -> Option<String> {
    let at = chrono::DateTime::from_timestamp_millis(unix_ms.try_into().ok()?)?;
    Some(at.with_timezone(&chrono::Local).format("%H:%M").to_string())
}

pub(crate) fn snapshot_detail(facts: Vec<TimelineFact>) -> ToolDetail {
    conversation::snapshot_detail(facts, presentation())
}

pub(crate) fn remote_preview(bytes: &[u8]) -> Result<ToolDetail, &'static str> {
    conversation::remote_preview(bytes, tr)
}

#[cfg(test)]
mod tests;
