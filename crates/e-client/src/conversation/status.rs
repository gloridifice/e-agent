use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Active,
    Success,
    Failure,
    Cancelled,
    Stopped,
    Unconfirmed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    pub attempt: Option<u64>,
    pub maximum: Option<u64>,
    #[serde(skip)]
    pub wait: Option<(Instant, Duration)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub retry: Option<Retry>,
    pub phase: Phase,
    pub reason: String,
    #[serde(skip, default = "Instant::now")]
    pub started: Instant,
}

impl Status {
    pub fn new(phase: Phase, reason: Option<String>) -> Self {
        Self {
            retry: None,
            phase,
            reason: reason.unwrap_or_default(),
            started: Instant::now(),
        }
    }

    pub fn text(&self, now: Instant, tr: super::Translate) -> (Option<String>, String) {
        use Phase::*;
        let Some(retry) = &self.retry else {
            let label = match self.phase {
                Active => tr("正在压缩上下文", "Compacting context"),
                Success => tr("上下文压缩完成", "Context compacted"),
                Failure => tr("上下文压缩失败", "Context compaction failed"),
                _ => tr("压缩结果未确认", "Compaction result unconfirmed"),
            };
            return (None, self.with_reason(label));
        };
        let count = retry.attempt.map(|n| match retry.maximum {
            Some(max) => format!("{n}/{max}"),
            None => n.to_string(),
        });
        let info = match self.phase {
            Active => {
                let left = retry
                    .wait
                    .map(|(until, _)| until.saturating_duration_since(now))
                    .unwrap_or_default();
                if !left.is_zero() {
                    let s = left.as_secs() + u64::from(left.subsec_nanos() != 0);
                    let time = format!("{:02}:{:02}", s / 60, s % 60);
                    self.with_reason(
                        &tr("{time} 后重试", "Retry in {time}").replace("{time}", &time),
                    )
                } else if self.reason.is_empty() {
                    tr("正在重试", "Retrying").into()
                } else {
                    self.reason.clone()
                }
            }
            Success => tr("重试成功", "Retry succeeded").into(),
            Failure => self.with_reason(tr("重试失败", "Retry failed")),
            Cancelled => tr("已取消重试", "Retry cancelled").into(),
            Stopped => self.with_reason(tr("已停止重试", "Retry stopped")),
            Unconfirmed => self.with_reason(tr("重试结果未确认", "Retry result unconfirmed")),
        };
        (count, info)
    }

    fn with_reason(&self, label: &str) -> String {
        if self.reason.is_empty() {
            label.into()
        } else {
            format!("{label} · {}", self.reason)
        }
    }
}
