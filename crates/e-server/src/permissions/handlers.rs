use e_runtime::{
    AgentRequest, ApprovalAction, ApprovalDecision, ApprovalField, ApprovalKey, ApprovalReview,
    ApprovalScope, LaunchPolicy, ToolOperation as Op,
};
use serde::Deserialize;
use serde_json::{json, Value};

/// Adapters bind requests to live native calls before passing their evidence here.
/// Only use a native override if a subsequent turn can narrow it without killing work.
pub(crate) trait Handler {
    type Request<'a>
    where
        Self: Sized;
    fn operation(&self, request: Self::Request<'_>) -> Option<Op>
    where
        Self: Sized;

    fn confirmation(&self, _request: Confirmation<'_>) -> Option<Op> {
        None
    }
    fn launch(&self, _id: &str) -> LaunchPolicy {
        LaunchPolicy::NativeDefault
    }
    fn answer(&self, key: ApprovalKey, decision: ApprovalDecision) -> AgentRequest {
        AgentRequest::DecideApproval { key, decision }
    }
}

pub(crate) struct Pi;
pub(crate) struct Confirmation<'a> {
    pub title: &'a str,
    pub message: &'a str,
}
impl Pi {
    pub(crate) fn child_review(
        key: ApprovalKey,
        title: &str,
        message: &str,
    ) -> Option<ApprovalReview> {
        let review = ApprovalReview {
            automation: Pi.operation(Confirmation { title, message }),
            key,
            action: ApprovalAction::Permission,
            scope: ApprovalScope::Once,
            fields: vec![ApprovalField {
                label: "Pi".into(),
                value: if message.is_empty() { title } else { message }.into(),
            }],
            reason: None,
            child_task: None,
        };
        review.is_reviewable(title).then_some(review)
    }
    pub(crate) fn choice<'a>(
        title: Option<&'a str>,
        message: Option<&'a str>,
        options: &[String],
    ) -> Option<(&'a str, &'a str, String, String)> {
        let (title, message) = match message {
            Some(text) => (title?, text),
            None => title?.split_once('\n')?,
        };
        if title.contains('\n') {
            return None;
        }
        Pi.operation(Confirmation { title, message })?;
        let mut once = None;
        let mut deny = None;
        for option in options {
            match option.trim().to_ascii_lowercase().as_str() {
                "allow once" | "approve once" | "允许一次" | "仅允许一次" if once.is_none() => {
                    once = Some(option.clone())
                }
                "deny" | "reject" | "deny once" | "拒绝" if deny.is_none() => {
                    deny = Some(option.clone())
                }
                "always allow" | "allow always" | "始终允许" => (),
                _ => return None,
            }
        }
        Some((title, message, once?, deny?))
    }
}
impl Handler for Pi {
    type Request<'a> = Confirmation<'a>;
    fn confirmation(&self, request: Confirmation<'_>) -> Option<Op> {
        self.operation(request)
    }
    fn operation(&self, Confirmation { title, message }: Confirmation<'_>) -> Option<Op> {
        let normalized = message.to_ascii_lowercase();
        if message.trim().is_empty()
            || [
                "always allow",
                "allow always",
                "for this session",
                "permanently",
                "authenticate",
                "sign in",
                "trust this",
                "始终允许",
                "永久授权",
                "信任此",
                "登录",
            ]
            .iter()
            .any(|marker| normalized.contains(marker))
        {
            return None;
        }
        let line = match title.trim().to_ascii_lowercase().as_str() {
            "allow command?"
            | "run command?"
            | "approve command"
            | "bash permission"
            | "allow bash?"
            | "允许执行命令？"
            | "执行命令？" => message,
            "tool permission"
            | "tool approval"
            | "permission required"
            | "工具授权"
            | "工具审批"
            | "权限请求" => {
                if let Some(cmd) = message
                    .strip_prefix("Bash: ")
                    .or_else(|| message.strip_prefix("Command: "))
                    .or_else(|| message.strip_prefix("命令："))
                {
                    cmd
                } else if message
                    .strip_prefix("Read: ")
                    .is_some_and(|v| !v.trim().is_empty())
                {
                    return Some(Op::Read);
                } else if ["Edit: ", "Write: ", "Delete: ", "修改文件：", "写入文件："]
                    .iter()
                    .any(|prefix| {
                        message
                            .strip_prefix(prefix)
                            .is_some_and(|v| !v.trim().is_empty())
                    })
                {
                    return Some(Op::Change);
                } else {
                    return None;
                }
            }
            "allow file read?" => return Some(Op::Read),
            "allow file edit?" | "allow file write?" | "允许修改文件？" => {
                return Some(Op::Change)
            }
            _ => return None,
        };
        (!line.trim().is_empty()).then(|| Op::Command {
            line: line.into(),
            exact: true,
        })
    }
    fn answer(&self, key: ApprovalKey, decision: ApprovalDecision) -> AgentRequest {
        AgentRequest::ApprovalAnswer {
            id: key.request_id,
            allow: decision == ApprovalDecision::Approve,
        }
    }
}

pub(crate) struct Codex;
pub(crate) enum CodexRequest<'a> {
    Command { line: &'a str, cwd: Option<&'a str> },
    Patch,
    TurnGrant,
}
impl Handler for Codex {
    type Request<'a> = CodexRequest<'a>;
    fn operation(&self, request: Self::Request<'_>) -> Option<Op> {
        Some(match request {
            CodexRequest::Command { line, cwd } => Op::Command {
                line: line.into(),
                exact: cwd.is_some_and(|p| std::path::Path::new(p).is_absolute()),
            },
            CodexRequest::Patch => Op::Change,
            CodexRequest::TurnGrant => Op::Grant,
        })
    }
    fn launch(&self, id: &str) -> LaunchPolicy {
        LaunchPolicy::Managed {
            conversation: id.into(),
        }
    }
}

pub(crate) struct Claude;
impl Handler for Claude {
    type Request<'a> = &'a str;
    fn operation(&self, tool: &str) -> Option<Op> {
        match tool {
            "Edit" | "Write" => Some(Op::Change),
            "Read" | "Grep" | "Glob" => Some(Op::Read),
            _ => None,
        }
    }
}

pub(crate) struct AcpCall<'a> {
    pub kind: Option<&'a str>,
    pub command: Option<&'a str>,
    pub exact: bool,
    pub mcp: bool,
}
pub(crate) struct Acp;
impl Handler for Acp {
    type Request<'a> = AcpCall<'a>;
    fn operation(&self, call: AcpCall<'_>) -> Option<Op> {
        if call.mcp {
            return Some(Op::Native);
        }
        match call.kind? {
            "execute" => Some(call.command.map_or(Op::Native, |line| Op::Command {
                line: line.into(),
                exact: call.exact,
            })),
            "read" | "search" => Some(Op::Read),
            "edit" | "move" | "delete" => Some(Op::Change),
            "fetch" | "think" => Some(Op::Native),
            _ => None,
        }
    }
}

pub(crate) struct Dsh;
pub(crate) enum DshCall<'a> {
    Acp(AcpCall<'a>),
    Bridge(&'a str),
}
impl Handler for Dsh {
    type Request<'a> = DshCall<'a>;
    fn operation(&self, call: DshCall<'_>) -> Option<Op> {
        match call {
            DshCall::Acp(call) => Acp.operation(call),
            DshCall::Bridge(arguments) => {
                let input: Value = serde_json::from_str(arguments).ok()?;
                input.as_object()?;
                Some(Op::Native)
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choice<'a> {
    option_id: &'a str,
    kind: &'a str,
}
impl Acp {
    pub(crate) fn mcp(tool: &Value) -> bool {
        tool["_meta"]["is_mcp_tool_call"] == true
            && tool["name"]
                .as_str()
                .is_some_and(|name| !name.trim().is_empty())
            && tool["rawInput"].is_object()
    }
    /// Preserve native evidence only for opaque calls, never after conflicting typed fields.
    pub(crate) fn fallback(
        key: ApprovalKey,
        title: &str,
        kind: Option<&str>,
        input: Option<&Value>,
        locations: &[Value],
        content: &[Value],
    ) -> Option<ApprovalReview> {
        let input = input.filter(|v| !v.is_null());
        if input.is_some_and(|v| !v.is_object()) || title.trim().is_empty() || title.contains('\n')
        {
            return None;
        }
        let mut fields = vec![
            ApprovalField {
                label: "Native tool".into(),
                value: title.into(),
            },
            ApprovalField {
                label: "Kind".into(),
                value: kind.unwrap_or("Not provided").into(),
            },
        ];
        if let Some(input) = input {
            fields.push(ApprovalField {
                label: "Native arguments".into(),
                value: input.to_string(),
            });
        }
        for (label, items) in [("Locations", locations), ("Content", content)] {
            if !items.is_empty() {
                fields.push(ApprovalField {
                    label: label.into(),
                    value: serde_json::to_string(items).ok()?,
                });
            }
        }
        if fields.len() == 2 {
            return None;
        }
        Some(ApprovalReview {
            key,
            action: ApprovalAction::Permission,
            scope: ApprovalScope::Once,
            fields,
            reason: None,
            child_task: None,
            automation: None,
        })
    }
    pub(crate) fn choices(value: &Value) -> Option<(String, Option<String>)> {
        let options = value.as_array()?;
        if options.len() > 32 {
            return None;
        }
        let mut ids = std::collections::HashSet::new();
        let (mut allow, mut deny) = (None, None);
        for option in options {
            let Choice { option_id, kind } = Choice::deserialize(option).ok()?;
            if option_id.trim().is_empty()
                || option_id.len() > 256
                || option_id.chars().any(char::is_control)
                || !ids.insert(option_id)
            {
                return None;
            }
            match kind {
                "allow_once" if allow.is_none() => allow = Some(option_id.into()),
                "reject_once" if deny.is_none() => deny = Some(option_id.into()),
                "allow_always" | "reject_always" => (),
                _ => return None,
            }
        }
        Some((allow?, deny))
    }
    pub(crate) fn response(id: &Value, selected: Option<&str>) -> Value {
        let outcome = selected.map_or_else(
            || json!({"outcome":"cancelled"}),
            |option| json!({"outcome":"selected","optionId":option}),
        );
        json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}})
    }
}
