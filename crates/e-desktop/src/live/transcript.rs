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

pub(super) fn observation(status: e_runtime::shared_session::ObservationStatus) -> Option<String> {
    use e_runtime::shared_session::{ObservationReason::*, ObservationStatus::*};
    Some(match status {
        Clear => return None,
        Degraded { reason, count } => {
            let detail = match reason {
                Compatibility | InvalidRecord | OversizedRecord => tr(
                    "部分 Agent 更新无法解析",
                    "Some agent updates couldn't be read",
                ),
                UnsupportedRequest => tr(
                    "请求不受支持，未批准",
                    "Unsupported request — no approval granted",
                ),
                Projection | Capacity => {
                    tr("部分 Agent 更新未显示", "Some agent updates aren't shown")
                }
                Preview => tr("部分预览不可用", "Some previews are unavailable"),
                Storage => tr("会话记录可能不完整", "Saved history may be incomplete"),
                MissingEvidence => tr(
                    "正在等待 Agent 确认操作状态",
                    "Waiting for the agent to confirm the operation",
                ),
            };
            format!("{detail} ×{count}")
        }
        Reconnecting { attempt, max } => format!(
            "{} {attempt}/{max}",
            tr("正在重新连接 Agent", "Reconnecting to agent")
        ),
        Restored { omitted: 0 } => tr("已恢复接收 Agent 更新", "Agent updates restored").into(),
        Restored { omitted } => format!(
            "{} {omitted}",
            tr(
                "已恢复接收 Agent 更新，遗漏条数：",
                "Agent updates restored. Missed updates:"
            )
        ),
        Stopped => tr("已确认 Agent 停止", "Agent stop confirmed").into(),
        CleanupUnverified => tr(
            "无法确认 Agent 已停止",
            "Could not verify that the agent stopped",
        )
        .into(),
    })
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
