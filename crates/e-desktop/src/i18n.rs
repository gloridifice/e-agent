use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        LazyLock,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "fr")]
    French,
    #[serde(rename = "ja")]
    Japanese,
    #[serde(rename = "de")]
    German,
    #[serde(rename = "es")]
    Spanish,
    #[serde(rename = "ko")]
    Korean,
}

// The single Desktop window and its driver share one locale.
static ACTIVE: AtomicU8 = AtomicU8::new(Language::Chinese as u8);

impl Language {
    pub const ALL: [Self; 7] = [
        Self::Chinese,
        Self::English,
        Self::French,
        Self::Japanese,
        Self::German,
        Self::Spanish,
        Self::Korean,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Chinese => "简体中文",
            Self::English => "English",
            Self::French => "Français",
            Self::Japanese => "日本語",
            Self::German => "Deutsch",
            Self::Spanish => "Español",
            Self::Korean => "한국어",
        }
    }

    pub fn activate(self) {
        ACTIVE.store(self as u8, Ordering::Relaxed);
    }

    fn active() -> Self {
        match ACTIVE.load(Ordering::Relaxed) {
            x if x == Self::Chinese as u8 => Self::Chinese,
            x if x == Self::French as u8 => Self::French,
            x if x == Self::Japanese as u8 => Self::Japanese,
            x if x == Self::German as u8 => Self::German,
            x if x == Self::Spanish as u8 => Self::Spanish,
            x if x == Self::Korean as u8 => Self::Korean,
            _ => Self::English,
        }
    }

    fn translated(self, source: &str) -> Option<&'static str> {
        let catalog = match self {
            Self::Chinese | Self::English => return None,
            Self::French => &*FR,
            Self::Japanese => &*JA,
            Self::German => &*DE,
            Self::Spanish => &*ES,
            Self::Korean => &*KO,
        };
        catalog.get(source).map(String::as_str)
    }

    pub(crate) fn text(self, zh: &'static str, en: &'static str) -> &'static str {
        if self == Self::Chinese {
            zh
        } else {
            self.translated(en).unwrap_or(en)
        }
    }
}

macro_rules! catalog {
    ($name:ident, $code:literal) => {
        static $name: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
            serde_json::from_str(include_str!(concat!("../locales/", $code, ".json")))
                .expect("invalid embedded Desktop locale")
        });
    };
}
catalog!(FR, "fr");
catalog!(JA, "ja");
catalog!(DE, "de");
catalog!(ES, "es");
catalog!(KO, "ko");

pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    Language::active().text(zh, en)
}

pub fn context_recovery(recovery: e_runtime::shared_session::ContextRecovery) -> String {
    use e_runtime::shared_session::ContextRecovery;
    match recovery {
        ContextRecovery::Summary => tr(
            "已使用会话摘要恢复上下文。",
            "Restored context from the conversation summary.",
        ).into(),
        ContextRecovery::Partial { turns: Some(turns) } => tr(
            "已用最近 {count} 轮对话恢复部分上下文，完整历史仍可查看。",
            "Restored partial context. Recent turns included: {count}. Full history is still available.",
        ).replace("{count}", &turns.to_string()),
        ContextRecovery::Partial { turns: None } => tr(
            "仅恢复了部分上下文，完整历史仍可查看。",
            "Restored partial context. Full history is still available.",
        ).into(),
    }
}

pub fn session_failure(message: &str) -> std::borrow::Cow<'_, str> {
    use e_runtime::agent::dsh_notice as dsh;
    let language = Language::active();
    if language == Language::English {
        return message.into();
    }
    let detail = message
        .strip_prefix("Prompt was not sent: ")
        .unwrap_or(message);
    let diagnostic = detail
        .strip_suffix(dsh::INSTALL)
        .unwrap_or(detail)
        .trim_end();
    if language != Language::Chinese {
        return match diagnostic {
            dsh::MISSING | dsh::INCOMPATIBLE | dsh::STARTUP => language
                .translated(diagnostic)
                .map(|translated| format!("{translated} {}", dsh::INSTALL))
                .map_or_else(|| message.into(), Into::into),
            dsh::AUTH
            | dsh::DISCONNECTED
            | dsh::TIMEOUT
            | e_runtime::shared_session::RecoveryState::DISCONNECTED => {
                language.translated(diagnostic).unwrap_or(message).into()
            }
            _ => message.into(),
        };
    }
    let hint = match diagnostic {
        dsh::MISSING => "未找到 DSH，请检查 EAGENT_DSH_ACP_EXECUTABLE 或安装 DSH：",
        dsh::INCOMPATIBLE => "当前 DSH 与 ACP v1 不兼容，请更新到兼容版本：",
        dsh::STARTUP => "DSH 无法以 --profile acp 启动。如果缺少 acp 配置，请更新 DSH：",
        dsh::AUTH => return "DSH 需要身份验证，请检查 DSH 的登录或凭据配置。".into(),
        dsh::DISCONNECTED => {
            return "DSH 连接已断开，无法确认上次请求的结果。该请求不会重发。".into();
        }
        e_runtime::shared_session::RecoveryState::DISCONNECTED => {
            return "Agent 连接已断开，未确认的输入不会重发。".into();
        }
        dsh::TIMEOUT => return "DSH ACP 启动超时，请检查 DSH 命令和网络连接。".into(),
        _ => return message.into(),
    };
    format!("{hint}{}", dsh::INSTALL).into()
}

pub fn action_name(action: e_frontend::key_mapping::Action) -> &'static str {
    use e_frontend::key_mapping::Action::*;
    match action {
        PrintHelp => tr("快捷键帮助", "Shortcut help"),
        NewConversation => tr("新建会话", "New conversation"),
        NewTerminal => tr("新建会话终端", "New conversation terminal"),
        NewDockTerminal => tr("新建 Dock 终端", "New dock terminal"),
        CloseTab => tr(
            "关闭标签页，隐藏空闲会话（临时会话直接删除）",
            "Close tab and hide idle session (delete if temporary)",
        ),
        Search => tr("搜索会话", "Search conversations"),
        ToggleVoice => tr("开始或停止听写", "Start or stop dictation"),
        ToggleSidebar => tr("切换项目栏", "Toggle projects"),
        PreviousSession => tr("项目栏上一个会话", "Previous sidebar conversation"),
        NextSession => tr("项目栏下一个会话", "Next sidebar conversation"),
        PreviousTab => tr("左侧标签页", "Tab to the left"),
        NextTab => tr("右侧标签页", "Tab to the right"),
        TogglePreview => tr("切换预览", "Toggle preview"),
        OpenSettings => tr("打开设置", "Open Settings"),
        ZoomIn => tr("放大", "Zoom in"),
        ZoomOut => tr("缩小", "Zoom out"),
        ResetZoom => tr("重置缩放", "Reset zoom"),
        Previous => tr("后退", "Go back"),
        Next => tr("前进", "Go forward"),
        ChooseModel => tr("选择模型", "Choose model"),
        ChooseEffort => tr("选择推理强度", "Choose effort"),
        PageUp => tr("向上翻页", "Page up"),
        PageDown => tr("向下翻页", "Page down"),
        MoveStart => tr("跳到顶部", "Go to top"),
        MoveEnd => tr("跳到底部", "Go to bottom"),
        NewLine => tr("换行", "New line"),
        CancelOrInterrupt => tr("取消排队或中断", "Cancel queued message or interrupt"),
        Send => tr("发送", "Send"),
        SendAsap => tr("插入", "Steering"),
        SendAfterTurn => tr("本轮结束后发送", "Send after turn"),
        _ => unreachable!("not a desktop action"),
    }
}

pub fn scope_name(scope: e_frontend::key_mapping::Scope) -> &'static str {
    use e_frontend::key_mapping::Scope::*;
    match scope {
        Global => tr("全局", "Global"),
        Message => tr("会话", "Conversation"),
        MessageIdle => tr("空闲时", "Idle"),
        MessageWorking => tr("处理时", "Working"),
        _ => scope.name(),
    }
}

#[cfg(test)]
mod tests {
    use super::Language;
    use e_runtime::ApprovalReason;

    #[test]
    fn new_locales_persist_and_translate_settings_and_approval_reasons() {
        for (language, code, label) in [
            (Language::French, "fr", "Langue"),
            (Language::Japanese, "ja", "言語"),
            (Language::German, "de", "Sprache"),
            (Language::Spanish, "es", "Idioma"),
            (Language::Korean, "ko", "언어"),
        ] {
            let wire = serde_json::to_value(language).unwrap();
            assert_eq!(wire, code);
            assert_eq!(serde_json::from_value::<Language>(wire).unwrap(), language);
            assert_eq!(language.text("语言", "Language"), label);
            let policy = ApprovalReason::ManualPolicy;
            assert_ne!(
                language.text(policy.explanation(true), policy.explanation(false)),
                policy.explanation(false)
            );
        }
    }
}
