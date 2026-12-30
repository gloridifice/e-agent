use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
}

// The single desktop window and the driver threads share one UI language.
static ENGLISH: AtomicBool = AtomicBool::new(false);

impl Language {
    pub fn activate(self) {
        ENGLISH.store(self == Self::English, Ordering::Relaxed);
    }
}

pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if ENGLISH.load(Ordering::Relaxed) {
        en
    } else {
        zh
    }
}

pub fn session_failure(message: &str) -> std::borrow::Cow<'_, str> {
    use e_runtime::agent::dsh_notice as dsh;
    if ENGLISH.load(Ordering::Relaxed) {
        return message.into();
    }
    let detail = message
        .strip_prefix("Prompt was not sent: ")
        .unwrap_or(message);
    let diagnostic = detail
        .strip_suffix(dsh::INSTALL)
        .unwrap_or(detail)
        .trim_end();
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
