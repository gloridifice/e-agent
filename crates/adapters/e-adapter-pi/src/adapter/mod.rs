//! Project Pi records into session, catalog and timeline evidence.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use e_runtime::agent::{
    timeline::{TimelineFact, TimelineRecord},
    AgentEvent, AgentStatus, CatalogEvent, CommandDescriptor, InteractionEvent, SessionEvent,
    Skill, TimelineEvent,
};
use serde_json::Value;

use super::protocol::{RpcCommand, RpcRecord};

#[derive(Debug, Default)]
pub struct AdapterOutput {
    pub events: Vec<AgentEvent>,
}

impl AdapterOutput {
    fn event(event: AgentEvent) -> Self {
        Self {
            events: vec![event],
        }
    }

    fn merge(&mut self, mut other: Self) {
        self.events.append(&mut other.events);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingExtensionUi {
    Select,
    Confirm,
    Input,
    Editor,
}

const FAST_STATUS_KEY: &str = "pi-effort-fast";
pub const RELOAD_COMMAND: &str = "__pie_reload_v1";

pub struct PiAdapter {
    cwd: PathBuf,
    session_root: PathBuf,
    next_id: u64,
    next_sequence: u64,
    current_turn: u64,
    is_streaming: bool,
    retry: retry::RetryState,
    session_id: String,
    session_name: Option<String>,
    /// First-user-message fallback title, mirroring `session_index` so the
    /// status bar matches the session list for unnamed sessions.
    derived_title: Option<String>,
    /// Last title reported to the frontend; suppresses duplicate events.
    emitted_title: Option<String>,
    fast_enabled: bool,
    reload_available: bool,
    side_available: bool,
    mcp_available: bool,
    active_compaction_model: Option<String>,
    active_compaction_id: Option<String>,
    active_compaction_automatic: Option<bool>,
    last_attached_session: Option<String>,
    saved_session: bool,
    current_model: Option<Value>,
    available_models: Vec<Value>,
    thinking_level: Option<String>,
    /// Pi emits both `tool_execution_end` and the durable `message_end` for
    /// one result. Retain the id only until that duplicate message arrives.
    pending_tool_result_messages: HashSet<String>,
    preparing_tools: HashMap<u64, tool::PreparingTool>,
    extension_ui: HashMap<String, PendingExtensionUi>,
    notices: notice::Notices,
    pub(crate) shared_extension_ui: bool,
}

impl PiAdapter {
    pub fn native_session_id(&self) -> &str {
        &self.session_id
    }

    pub(super) fn compaction_location(&self) -> Option<super::checkpoint::Location> {
        Some(super::checkpoint::Location {
            directory: self.session_root.clone(),
            cwd: self.cwd.clone(),
            file: self.last_attached_session.clone()?,
            session: self.session_id.clone(),
        })
    }

    pub fn side_sessions_available(&self) -> bool {
        self.side_available && self.last_attached_session.is_some()
    }

    pub fn tip_availability(&self) -> super::Availability {
        super::Availability {
            attached_session: self.last_attached_session.clone(),
            saved_session: self.saved_session,
            side_sessions: self.side_sessions_available(),
        }
    }

    pub fn new(cwd: impl Into<PathBuf>, session_root: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            session_root: session_root.into(),
            next_id: 1,
            next_sequence: 1,
            current_turn: 0,
            is_streaming: false,
            retry: retry::RetryState::default(),
            session_id: "pi-starting".into(),
            session_name: None,
            derived_title: None,
            emitted_title: None,
            reload_available: false,
            side_available: false,
            mcp_available: false,
            active_compaction_model: None,
            active_compaction_id: None,
            active_compaction_automatic: None,
            fast_enabled: false,
            last_attached_session: None,
            saved_session: false,
            current_model: None,
            available_models: Vec::new(),
            thinking_level: None,
            pending_tool_result_messages: HashSet::new(),
            preparing_tools: HashMap::new(),
            extension_ui: HashMap::new(),
            notices: notice::Notices::default(),
            shared_extension_ui: false,
        }
    }

    pub(super) fn dispatch_skill_echo(expanded: &str, name: &str, body: &str) -> bool {
        content::pi_skill_parts(expanded)
            .is_some_and(|(got_name, _, got_body)| got_name == name && got_body == body)
    }

    pub(super) fn dispatch_has_model(&self, provider: &str, id: &str) -> bool {
        self.available_models
            .iter()
            .any(|model| model["provider"] == provider && model["id"] == id)
    }

    pub(super) fn dispatch_state(&mut self, data: &Value) -> Vec<AgentEvent> {
        let mut output = session::state_response(self, Some(data));
        output.merge(model::available_model_catalog(self));
        output.events
    }

    pub(super) fn dispatch_attachment(&mut self, data: &Value) -> Vec<AgentEvent> {
        self.last_attached_session = None;
        self.current_turn = 0;
        self.pending_tool_result_messages.clear();
        self.preparing_tools.clear();
        self.derived_title = None;
        self.dispatch_state(data)
    }

    // Shared resume displays the durable e transcript, not a second copy of native history.
    pub(super) fn shared_resume_snapshot(&mut self, messages: &[Value]) -> AgentEvent {
        self.current_turn = messages.iter().filter(|m| m["role"] == "assistant").count() as u64;
        AgentEvent::Timeline(TimelineEvent::Snapshot {
            records: Vec::new(),
            truncated: !messages.is_empty(),
        })
    }

    pub fn startup_commands(&mut self) -> Vec<RpcCommand> {
        self.refresh_commands()
    }

    pub fn record(&mut self, record: RpcRecord) -> AdapterOutput {
        match record.kind.as_str() {
            "response" => response::dispatch(self, record),
            "extension_ui_request" => extension::request(self, record),
            "agent_start" => {
                self.pending_tool_result_messages.clear();
                self.is_streaming = true;
                retry::started(self);
                let mut output = self.timeline(TimelineFact::RunStarted);
                output.events.push(AgentEvent::Session(SessionEvent::Status(
                    AgentStatus::Running,
                )));
                output
            }
            "agent_settled" => {
                if self.shared_extension_ui {
                    self.extension_ui.clear();
                }
                self.pending_tool_result_messages.clear();
                self.is_streaming = false;
                let mut output =
                    tool::finish_preparations(self, e_runtime::agent::ActivityState::Cancelled);
                output.merge(self.timeline(TimelineFact::RunFinished));
                let aborted = record.bool("aborted") == Some(true);
                output.merge(retry::native_settled(self, aborted));
                output
                    .events
                    .push(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)));
                output
            }
            "turn_start" => {
                self.current_turn = self.current_turn.saturating_add(1);
                let mut output = self.timeline(TimelineFact::TurnStart);
                output.merge(retry::turn_started(self));
                output
            }
            "turn_end" => retry::turn_ended(self, &record),
            "message_start"
                if record.field("message").is_some_and(|message| {
                    message.get("role").and_then(Value::as_str) == Some("assistant")
                }) =>
            {
                tool::finish_preparations(self, e_runtime::agent::ActivityState::Cancelled)
            }
            "message_update" => tool::message_update(self, &record),
            "message_end" => {
                let mut output = record
                    .field("message")
                    .map(|message| session::live_message(self, message))
                    .unwrap_or_default();
                if let Some(message) = record.field("message") {
                    if message.get("role").and_then(Value::as_str) == Some("assistant") {
                        let state = match message.get("stopReason").and_then(Value::as_str) {
                            Some("error" | "length") => {
                                Some(e_runtime::agent::ActivityState::Failure)
                            }
                            Some("aborted") => Some(e_runtime::agent::ActivityState::Cancelled),
                            _ => None,
                        };
                        if let Some(state) = state {
                            output.merge(tool::finish_preparations(self, state));
                        }
                    }
                    retry::message(self, message);
                }
                output
            }
            "tool_execution_start" => tool::tool_start(self, &record),
            "tool_execution_end" => tool::tool_end(self, &record),
            "compaction_start" => {
                let id = self.request_id("compaction");
                let automatic = compaction::is_automatic(record.string("reason"));
                self.active_compaction_id = Some(id.clone());
                self.active_compaction_automatic = Some(automatic);
                self.active_compaction_model = if automatic {
                    None
                } else {
                    self.current_model.as_ref().and_then(compaction::model_name)
                };
                if automatic {
                    self.timeline(TimelineFact::AutoCompactionStarted { id })
                } else {
                    self.timeline(TimelineFact::CompactionStarted {
                        id,
                        model_name: self.active_compaction_model.clone(),
                    })
                }
            }
            "compaction_end" => {
                let error = record
                    .string("errorMessage")
                    .map(str::to_owned)
                    .or_else(|| {
                        (record.bool("aborted") == Some(true))
                            .then(|| "Compaction cancelled".into())
                    });
                let model_name = self.active_compaction_model.take();
                let id = self
                    .active_compaction_id
                    .take()
                    .unwrap_or_else(|| self.request_id("compaction"));
                let automatic = self
                    .active_compaction_automatic
                    .take()
                    .unwrap_or_else(|| compaction::is_automatic(record.string("reason")));
                let summary = record
                    .field("result")
                    .and_then(|v| v.get("summary"))
                    .and_then(Value::as_str)
                    .filter(|_| error.is_none());
                let mut output = if automatic {
                    self.timeline(TimelineFact::AutoCompactionFinished { id, error })
                } else {
                    self.timeline(TimelineFact::CompactionFinished {
                        id,
                        model_name,
                        error,
                    })
                };
                if let Some(summary) = summary {
                    output.events.push(AgentEvent::Compacted {
                        summary: summary.chars().take(3000).collect(),
                    });
                }
                output
            }
            "auto_retry_start" => retry::native_scheduled(self, &record),
            "auto_retry_end" => retry::native_finished(self, &record),
            "extension_error" => {
                AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::Error {
                    code: "pi-extension".into(),
                    message: record
                        .string("error")
                        .unwrap_or("Pi extension error")
                        .to_owned(),
                }))
            }
            "queue_update" => queue::update(self, &record),
            "agent_end"
            | "message_start"
            | "tool_execution_update"
            | "entry_appended"
            | "thinking_level_changed"
            | "session_info_changed" => AdapterOutput::default(),
            _ => self.extension_notice(&record),
        }
    }

    fn extension_notice(&mut self, record: &RpcRecord) -> AdapterOutput {
        self.notices
            .project(record)
            .map(|fact| self.timeline(fact))
            .unwrap_or_default()
    }

    fn commands_response(&mut self, data: Option<&Value>) -> AdapterOutput {
        let mut commands = [
            ("fork", "Fork from a previous user message"),
            ("clone", "Duplicate the current branch"),
        ]
        .into_iter()
        .map(|(name, description)| CommandDescriptor {
            name: name.into(),
            description: description.into(),
            input_hint: Some("[message]".into()),
        })
        .collect::<Vec<_>>();
        let mut skills = Vec::new();
        let mut mcp_get = false;
        let mut mcp_save = false;
        let mut native_mcp = false;
        self.reload_available = false;
        self.side_available = false;
        for command in data
            .and_then(|data| data.get("commands"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(name) = command.get("name").and_then(Value::as_str) else {
                continue;
            };
            if name == super::protocol::TEXT_COMMAND {
                continue;
            }
            if name == super::side::COMMAND {
                self.side_available = true;
                continue;
            }
            if name == super::protocol::MCP_GET {
                mcp_get = true;
                continue;
            }
            if name == super::protocol::MCP_SAVE {
                mcp_save = true;
                continue;
            }
            if name == super::protocol::MCP_OPEN {
                continue;
            }
            if name == "mcp" {
                native_mcp = command
                    .get("sourceInfo")
                    .and_then(|info| info.get("path"))
                    .and_then(Value::as_str)
                    == Some("builtin:mcp");
            }
            if matches!(name, "fork" | "clone" | super::protocol::STEER_COMMAND) {
                continue;
            }
            if name == RELOAD_COMMAND {
                self.reload_available = true;
                continue;
            }
            if e_runtime::agent::is_provider_login_command(name) {
                continue;
            }
            let description = command
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if command.get("source").and_then(Value::as_str) == Some("skill") {
                skills.push(Skill {
                    name: name.strip_prefix("skill:").unwrap_or(name).to_owned(),
                    description,
                });
                continue;
            }
            commands.push(CommandDescriptor {
                name: name.to_owned(),
                description,
                input_hint: None,
            });
        }
        if self.side_available {
            commands.retain(|command| command.name != "side");
            commands.push(CommandDescriptor {
                name: "side".into(),
                description: "Create, focus, close or swap a parallel conversation".into(),
                input_hint: Some("[clone|new|fork|close|swap]".into()),
            });
        }
        let available = native_mcp && mcp_get && mcp_save && self.reload_available;
        if self.shared_extension_ui && !available {
            commands.retain(|command| command.name != "mcp");
        }
        let mut output = AdapterOutput {
            events: vec![
                AgentEvent::Catalog(CatalogEvent::Commands(commands)),
                AgentEvent::Catalog(CatalogEvent::Skills(skills)),
            ],
        };
        if self.mcp_available != available {
            self.mcp_available = available;
            output
                .events
                .push(AgentEvent::Mcp(e_runtime::mcp::McpEvent::Available(
                    available,
                )));
        }
        output
    }

    fn timeline(&mut self, fact: TimelineFact) -> AdapterOutput {
        AdapterOutput::event(AgentEvent::Timeline(TimelineEvent::Append(
            self.record_fact(fact),
        )))
    }

    fn record_fact(&mut self, fact: TimelineFact) -> TimelineRecord {
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        TimelineRecord {
            sequence: Some(sequence),
            time_ms: None,
            surface: None,
            source_sequences: Vec::new(),
            fact,
        }
    }

    fn refresh_commands(&mut self) -> Vec<RpcCommand> {
        vec![
            RpcCommand::GetState {
                id: Some(self.request_id("state")),
            },
            RpcCommand::GetMessages {
                id: Some(self.request_id("messages")),
            },
            RpcCommand::GetCommands {
                id: Some(self.request_id("commands")),
            },
            RpcCommand::GetAvailableModels {
                id: Some(self.request_id("models")),
            },
        ]
    }

    fn request_id(&mut self, prefix: &str) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("pie-{prefix}-{id}")
    }

    fn protocol_error(&self, message: String) -> AdapterOutput {
        AdapterOutput::event(AgentEvent::Interaction(InteractionEvent::Error {
            code: "pi-protocol".into(),
            message,
        }))
    }
}

mod compaction;
mod content;
mod extension;
pub use extension::UNSUPPORTED_SHARED_DECISION;
mod model;
pub(crate) use model::normalize_model_providers;
pub(crate) mod notice;
mod queue;
mod response;
mod retry;
mod session;
mod status;
mod tool;

#[cfg(test)]
mod tests {
    use super::*;
    use super::{
        content::user_fact,
        tool::{tool_activity, tool_result_fact},
    };
    use e_tui::{
        agent::{
            timeline::ContentBlock,
            tool::{ToolActivity, ToolCapability, ToolReference},
        },
        preview::{MutationDiff, ToolPreview, ToolPreviewPrimary},
    };

    fn record(value: Value) -> RpcRecord {
        RpcRecord::from_value(value).unwrap()
    }

    #[test]
    fn skill_reads_match_live_and_snapshot_without_changing_preview_or_history() {
        for (path, expected_name) in [
            (r"C:\Users\user\.agents\skills\review\SKILL.md", "review"),
            ("/home/user/.pi/skills/audit/SKILL.md", "audit"),
            (".pi/skills/local/SKILL.md", "local"),
            ("SKILL.md", ""),
        ] {
            let mut adapter = PiAdapter::new("/repo", "sessions");
            let live = adapter.record(record(serde_json::json!({
                "type": "tool_execution_start", "toolCallId": "skill-read",
                "toolName": "read", "args": {"path": path}
            })));
            let replay = super::session::snapshot_message(
                &mut adapter,
                &serde_json::json!({
                    "role": "assistant", "content": [{"type": "toolCall", "id": "skill-read",
                    "name": "read", "arguments": {"path": path}}]
                }),
                Some(1),
            );
            let AgentEvent::Timeline(TimelineEvent::Append(live_record)) = &live.events[0] else {
                panic!()
            };
            let TimelineFact::ToolCall(activity) = &live_record.fact else {
                panic!()
            };
            assert_eq!(replay.last().unwrap().fact, live_record.fact);
            assert_eq!(activity.capability, ToolCapability::SkillRead);
            assert_eq!(activity.summary, expected_name);
            assert!(matches!(&activity.preview, Some(ToolPreview {
                primary: ToolPreviewPrimary::Location { path: location, .. }, ..
            }) if location == path));
            let operation =
                e_tui::execution_history::OperationStart::from_tool(activity, None, None);
            assert_eq!(
                operation.kind,
                e_tui::execution_history::OperationKind::Read
            );
        }
        for (name, path) in [
            ("read", "README.md"),
            ("read", "skill.md"),
            ("read", "SKILL.md.bak"),
            ("edit", "review/SKILL.md"),
        ] {
            assert_ne!(
                tool_activity("ordinary", name, serde_json::json!({"path": path})).capability,
                ToolCapability::SkillRead
            );
        }
    }

    #[test]
    fn custom_message_notices_have_the_same_live_and_snapshot_privacy() {
        use serde_json::json;
        let mut adapter = PiAdapter::new(".", "sessions");
        let messages = [
            json!({"role":"custom", "customType":"status-card", "display":true, "content":"Index built"}),
            json!({"role":"custom", "customType":"other-card", "content":[
                {"type":"reasoning", "text":"hidden"}, {"type":"text", "text":"Two"},
                {"type":"image", "data":"hidden"}, {"type":"text", "text":"parts"}
            ]}),
            json!({"role":"custom", "customType":"opt-out", "display":false, "content":"private"}),
            json!({"role":"custom", "customType":"pie-shared-steer", "display":true, "content":"private"}),
            json!({"role":"custom", "customType":"pie-app-task-result", "content":"private"}),
            json!({"role":"custom", "customType":"pie-side-v1", "display":true, "content":"private"}),
            json!({"role":"custom", "content":"   "}),
            json!({"role":"futureNotice", "content":"New role"}),
            json!({"role":"futureNotice", "display":false, "content":"private"}),
            json!({"role":"futureNotice", "customType":"pie-app-task-result", "content":"private"}),
            json!({"role":"futureNotice", "content":[{"type":"reasoning","text":"private"}]}),
            json!({"role":"pie-side-internal", "content":"private"}),
            json!({"role":"system", "content":"private"}),
        ];
        let live = messages
            .iter()
            .flat_map(|message| {
                adapter
                    .record(record(json!({"type":"message_end", "message":message})))
                    .events
            })
            .map(|event| match event {
                AgentEvent::Timeline(TimelineEvent::Append(record)) => record.fact,
                event => panic!("Unexpected custom-message event {event:?}"),
            })
            .collect::<Vec<_>>();
        let restored = adapter.record(record(json!({"type":"response", "command":"get_messages", "success":true, "data":{"messages": messages}})));
        let [AgentEvent::Timeline(TimelineEvent::Snapshot { records, .. })] =
            restored.events.as_slice()
        else {
            panic!("Expected one native history snapshot: {restored:?}");
        };
        let expected = [
            ("status-card", "Index built"),
            ("other-card", "Two\nparts"),
            ("futureNotice", "New role"),
        ]
        .map(|(kind, text)| TimelineFact::Custom {
            namespace: "pi".into(),
            kind: Some(kind.into()),
            summary: Some(text.into()),
        });
        assert_eq!(live, expected);
        assert_eq!(
            records
                .iter()
                .map(|record| record.fact.clone())
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn generic_notices_only_accept_bounded_inert_text() {
        use serde_json::json;
        let mut adapter = PiAdapter::new(".", "sessions");
        adapter.shared_extension_ui = true;
        for payload in [
            json!({"type":"cache_changed", "version":3, "count":128, "details":{"text":"private"}}),
            json!({"type":"plugin_message", "message":"\u{1b}[31munsafe"}),
            json!({"type":"plugin_message", "message":"{\"credential\":\"private\"}"}),
            json!({"type":"extension_ui_request", "method":"futureNotice", "id":"notice", "content":{"text":"opaque"}}),
            json!({"type":"extension_ui_request", "method":"setStatus", "statusKey":"ordinary", "statusText":"private", "message":{"text":"private"}}),
            json!({"type":"extension_ui_request", "method":"setWidget", "widgetKey":"pie-mcp-v1", "widgetLines":["private"]}),
            json!({"type":"extension_ui_request", "method":"futureNotice", "title":"pie-side-choice:internal"}),
            json!({"type":"extension_ui_request", "method":"futureNotice", "message":"Sign in to MCP server \"fixture\": https://private"}),
        ] {
            assert!(adapter.record(record(payload)).events.is_empty());
        }
        let text = "已更新。".repeat(600);
        let output = adapter.record(record(json!({"type":"extension_ui_request", "id":"long-notice", "method":"futureNotice", "content":text})));
        assert!(
            matches!(output.events.as_slice(), [AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
            fact: TimelineFact::Custom { summary: Some(summary), .. }, ..
        }))] if !summary.is_empty() && summary.len() <= 2048 && text.starts_with(summary))
        );
    }

    #[test]
    fn startup_queries_authoritative_surfaces() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let commands = adapter.startup_commands();
        assert_eq!(commands.len(), 4);
        assert!(matches!(commands[0], RpcCommand::GetState { .. }));
        assert!(matches!(commands[1], RpcCommand::GetMessages { .. }));
        assert!(matches!(commands[3], RpcCommand::GetAvailableModels { .. }));
    }

    #[test]
    fn skill_commands_are_kept_out_of_the_integrated_command_catalog() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let output = adapter.commands_response(Some(&serde_json::json!({
            "commands": [
                {"name":"review", "description":"Review", "source":"prompt"},
                {"name":"skill:code-review", "description":"Review code", "source":"skill"}
            ]
        })));
        assert!(matches!(
            output.events.as_slice(),
            [
                AgentEvent::Catalog(CatalogEvent::Commands(commands)),
                AgentEvent::Catalog(CatalogEvent::Skills(skills)),
            ] if commands.len() == 3
                && commands[0].name == "fork"
                && commands[1].name == "clone"
                && commands[2].name == "review"
                && skills.len() == 1
                && skills[0].name == "code-review"
        ));
    }

    #[test]
    fn expanded_skill_message_projects_as_injected_context() {
        let text = "<skill name=\"code-review\" location=\"C:/skills/code-review/SKILL.md\">\nReferences are relative to C:/skills/code-review.\n\nReview carefully.\n</skill>";
        let fact = user_fact(&serde_json::json!({
            "content": [{"type":"text", "text":text}]
        }));
        assert!(matches!(
            fact,
            TimelineFact::UserMessage { text: actual, source_kind, source, .. }
                if actual == text
                    && source_kind.as_deref() == Some("skill-invocation")
                    && source.kind.as_deref() == Some("skill-invocation")
                    && source.form.as_deref() == Some("instructions")
                    && source.summary.as_deref() == Some("code-review")
                    && source.producer.as_deref() == Some("pi")
        ));
    }
    #[test]
    fn skill_echo_uses_the_final_closing_tag_for_its_companion_message() {
        let text = "<skill name=\"review\" location=\"SKILL.md\">\nExample:\n</skill>\n\nKeep reading.\n</skill>\n\nCheck this file";
        let facts = super::content::user_facts(&serde_json::json!({ "content": text }));
        assert_eq!(facts.len(), 2);
        assert!(
            matches!(&facts[0], TimelineFact::UserMessage { text, source_kind: Some(kind), .. }
            if kind == "skill-invocation" && text.ends_with("Keep reading.\n</skill>"))
        );
        assert!(
            matches!(&facts[1], TimelineFact::UserMessage { text, source_kind: Some(kind), .. }
            if kind == "user" && text == "Check this file")
        );
    }

    #[test]
    fn user_image_content_remains_visible_in_the_timeline_projection() {
        let fact = user_fact(&serde_json::json!({
            "content": [
                {"type":"text", "text":"look"},
                {"type":"image", "data":"AA==", "mimeType":"image/png"}
            ]
        }));
        assert!(matches!(
            fact,
            TimelineFact::UserMessage { text, content, .. }
                if text == "look"
                    && content == vec![
                        ContentBlock::Text("look".into()),
                        ContentBlock::Image { label: "image".into() },
                    ]
        ));
    }

    #[test]
    fn snapshot_turns_seed_live_correlation_and_user_card_kind() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let snapshot = adapter.record(record(serde_json::json!({
            "type":"response", "id":"m", "command":"get_messages", "success":true,
            "data":{"messages":[
                {"role":"user","content":"old prompt"},
                {"role":"assistant","content":[{"type":"text","text":"old answer"}]}
            ]}
        })));
        assert!(matches!(
            &snapshot.events[0],
            AgentEvent::Timeline(TimelineEvent::Snapshot { records, .. })
                if matches!(
                    &records[1].fact,
                    TimelineFact::AssistantMessage { turn: Some(1), step: Some(0), .. }
                )
        ));

        adapter.record(record(serde_json::json!({"type":"turn_start"})));
        let user = adapter.record(record(serde_json::json!({
            "type":"message_end", "message":{"role":"user","content":"new prompt"}
        })));
        assert!(matches!(
            &user.events[0],
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::UserMessage { source_kind: Some(kind), .. }, ..
            })) if kind == "user"
        ));

        let delta = adapter.record(record(serde_json::json!({
            "type":"message_update", "usage":{},
            "assistantMessageEvent":{"type":"text_delta","delta":"new answer"}
        })));
        assert!(matches!(
            &delta.events[0],
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::AssistantChunk {
                    turn: Some(2),
                    step: Some(0),
                    ..
                },
                ..
            }))
        ));
    }

    #[test]
    fn native_retry_succeeds_once_on_first_thinking_delta() {
        use e_runtime::agent::timeline::LifecycleOutcome;
        let mut adapter = PiAdapter::new(".", "sessions");
        let mut emit = |value| adapter.record(record(value)).events;
        let scheduled =
            emit(serde_json::json!({"type":"auto_retry_start","attempt":2,"maxAttempts":3}));
        let [AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
            fact: TimelineFact::RetryScheduled { id, .. },
            ..
        }))] = scheduled.as_slice()
        else {
            panic!()
        };
        emit(serde_json::json!({"type":"turn_start"}));
        let chunk = |text: &str| serde_json::json!({"type":"message_update", "assistantMessageEvent":{"type":"thinking_delta","delta":text}});
        let finished = |event: &AgentEvent| {
            matches!(
                event,
                AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                    fact: TimelineFact::RetryFinished { .. },
                    ..
                }))
            )
        };
        assert!(!emit(chunk(" ")).iter().any(finished));
        let resumed = emit(chunk("Preparing fixtures"));
        assert!(matches!(resumed.as_slice(), [
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::RetryFinished { id: recovered, outcome: LifecycleOutcome::Success, .. }, ..
            })),
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord { fact: TimelineFact::AssistantChunk { .. }, .. }))
        ] if recovered == id));
        assert!(
            !emit(serde_json::json!({"type":"auto_retry_end","attempt":2,"success":true}))
                .iter()
                .any(finished)
        );
    }

    #[test]
    fn text_delta_and_tool_events_are_normalized() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let delta = adapter.record(record(serde_json::json!({
            "type":"message_update", "usage":{"input":3,"output":1},
            "assistantMessageEvent":{"type":"text_delta","delta":"hi"}
        })));
        assert!(matches!(
            &delta.events[0],
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::AssistantChunk { text, .. }, ..
            })) if text == "hi"
        ));

        let boundary = adapter.record(record(serde_json::json!({
            "type":"message_update", "assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"hi"}
        })));
        assert!(matches!(
            boundary.events.as_slice(),
            [AgentEvent::Timeline(TimelineEvent::Append(
                TimelineRecord {
                    fact: TimelineFact::AwaitingModel,
                    ..
                }
            ))]
        ));

        let tool = adapter.record(record(serde_json::json!({
            "type":"tool_execution_start", "toolCallId":"c1", "toolName":"read",
            "args":{"path":"src/lib.rs"}
        })));
        assert!(matches!(
            &tool.events[0],
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::ToolCall(ToolActivity {
                    capability: ToolCapability::Read,
                    ..
                }),
                ..
            }))
        ));
        let view = adapter.record(record(serde_json::json!({
            "type":"tool_execution_start", "toolCallId":"c2", "toolName":"view_image",
            "args":{"image_path":"shots/result.png"}
        })));
        assert!(matches!(
            &view.events[0],
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::ToolCall(ToolActivity {
                    capability: ToolCapability::View,
                    reference: Some(ToolReference::Path { path }), ..
                }), ..
            })) if path == "shots/result.png"
        ));
    }

    #[test]
    fn pi_bash_preserves_structured_exit_code() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let result = adapter.record(record(serde_json::json!({
            "type":"tool_execution_end", "toolCallId":"c1", "toolName":"bash",
            "result":{"structuredContent":{"exit_code":37}}, "isError":true
        })));
        assert!(matches!(
            result.events.as_slice(),
            [AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::ToolResult { execution_metrics: Some(metrics), .. },
                ..
            }))] if metrics.exit_code == Some(37)
        ));
    }

    #[test]
    fn pi_tool_result_is_projected_once_and_waits_for_turn_start() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let result = adapter.record(record(serde_json::json!({
            "type":"tool_execution_end", "toolCallId":"c1", "toolName":"read",
            "result":{"content":[{"type":"text","text":"ok"}]}, "isError":false
        })));
        assert!(matches!(
            result.events.as_slice(),
            [AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::ToolResult { activity_id, starts_thinking: false, .. },
                ..
            }))] if activity_id == "c1"
        ));

        let durable = adapter.record(record(serde_json::json!({
            "type":"message_end", "message":{
                "role":"toolResult", "toolCallId":"c1", "toolName":"read",
                "content":[{"type":"text","text":"ok"}], "isError":false
            }
        })));
        assert!(
            durable.events.is_empty(),
            "durable tool result duplicates the execution end"
        );

        let turn = adapter.record(record(serde_json::json!({"type":"turn_start"})));
        assert!(matches!(
            turn.events.as_slice(),
            [AgentEvent::Timeline(TimelineEvent::Append(
                TimelineRecord {
                    fact: TimelineFact::TurnStart,
                    ..
                }
            ))]
        ));
    }

    #[test]
    fn pi_edit_calls_use_ordered_mutation_hunks_for_current_and_legacy_inputs() {
        let current = tool_activity(
            "e1",
            "edit",
            serde_json::json!({
                "path":"src/lib.rs",
                "edits":[
                    {"oldText":"old one","newText":"new one"},
                    {"oldText":"old two","newText":"new two"}
                ]
            }),
        );
        assert!(current.preview.is_none());
        assert!(matches!(
            current.reference,
            Some(ToolReference::Hunks(ref hunks))
                if hunks.len() == 2
                    && hunks[0].path.as_deref() == Some("src/lib.rs")
                    && hunks[0].old.as_deref() == Some("old one")
                    && hunks[1].new.as_deref() == Some("new two")
        ));

        let legacy = tool_activity(
            "e2",
            "edit",
            serde_json::json!({
                "path":"src/legacy.rs", "oldText":"before", "newText":"after"
            }),
        );
        assert!(matches!(
            legacy.reference,
            Some(ToolReference::Hunks(ref hunks))
                if hunks.len() == 1
                    && hunks[0].old.as_deref() == Some("before")
                    && hunks[0].new.as_deref() == Some("after")
        ));
    }

    #[test]
    fn incomplete_pi_edit_soft_falls_back_to_path_or_json() {
        let with_path = tool_activity(
            "e1",
            "edit",
            serde_json::json!({"path":"src/lib.rs", "edits":[{"oldText":"old"}]}),
        );
        assert!(matches!(
            with_path.reference,
            Some(ToolReference::Path { ref path }) if path == "src/lib.rs"
        ));
        assert!(with_path.preview.is_none());

        let without_path = tool_activity(
            "e2",
            "edit",
            serde_json::json!({"edits":[{"oldText":"old"}]}),
        );
        assert!(without_path.reference.is_none());
        assert!(matches!(
            without_path.preview,
            Some(ToolPreview {
                primary: ToolPreviewPrimary::Json { .. },
                ..
            })
        ));
    }

    #[test]
    fn live_and_replayed_pi_edit_results_keep_authoritative_patch() {
        let patch = "--- src/lib.rs\n+++ src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let mut adapter = PiAdapter::new(".", "sessions");
        let live = adapter.record(record(serde_json::json!({
            "type":"tool_execution_end", "toolCallId":"e1", "toolName":"edit",
            "result":{"content":[{"type":"text","text":"ok"}],"details":{"patch":patch}},
            "isError":false
        })));
        assert!(matches!(
            &live.events[0],
            AgentEvent::Timeline(TimelineEvent::Append(TimelineRecord {
                fact: TimelineFact::ToolResult {
                    mutation_diff: Some(MutationDiff { source, .. }),
                    ..
                },
                ..
            })) if source == patch
        ));

        assert!(matches!(
            tool_result_fact(&serde_json::json!({
                "role":"toolResult", "toolCallId":"e2", "toolName":"edit",
                "content":[{"type":"text","text":"ok"}],
                "details":{"patch":patch}, "isError":false
            })),
            TimelineFact::ToolResult {
                mutation_diff: Some(MutationDiff { source, .. }),
                ..
            } if source == patch
        ));
        assert!(matches!(
            tool_result_fact(&serde_json::json!({
                "role":"toolResult", "toolCallId":"e3", "toolName":"edit",
                "content":[{"type":"text","text":"failed"}],
                "details":{"patch":patch}, "isError":true
            })),
            TimelineFact::ToolResult {
                mutation_diff: None,
                ..
            }
        ));
    }

    #[test]
    fn extension_editor_text_targets_the_frontend_composer() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let output = adapter.record(record(serde_json::json!({
            "type":"extension_ui_request", "id":"u0", "method":"set_editor_text",
            "text":"extension draft"
        })));
        assert!(matches!(
            output.events.as_slice(),
            [AgentEvent::Interaction(InteractionEvent::SetEditorText { text })]
                if text == "extension draft"
        ));
    }

    #[test]
    fn extension_select_projects_a_question() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let output = adapter.record(record(serde_json::json!({
            "type":"extension_ui_request", "id":"u1", "method":"select",
            "title":"Pick", "options":["A","B"]
        })));
        assert!(matches!(
            &output.events[0],
            AgentEvent::Interaction(InteractionEvent::Question { request_id, .. }) if request_id == "u1"
        ));
    }

    fn get_state_record(id: &str, session_file: &str) -> RpcRecord {
        record(serde_json::json!({
            "type":"response", "id":id, "command":"get_state", "success":true,
            "data":{
                "sessionId":"sess-1",
                "sessionFile":session_file,
                "sessionName":"Old",
                "isStreaming":false,
                "model":{"provider":"openai","id":"gpt-5"}
            }
        }))
    }

    #[test]
    fn same_session_state_refresh_does_not_re_attach() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let first = adapter.record(get_state_record("s1", "sessions/a.jsonl"));
        assert!(matches!(
            first.events.first(),
            Some(AgentEvent::Session(SessionEvent::Attached(attached)))
                if attached.id == "sessions/a.jsonl"
        ));

        // The model refresh after `/model` re-queries state for the same
        // session; re-emitting `Attached` would make the frontend drop a
        // pending `/new` draft and visibly jump back to the old conversation.
        let second = adapter.record(get_state_record("s2", "sessions/a.jsonl"));
        assert!(matches!(
            second.events.first(),
            Some(AgentEvent::Session(SessionEvent::Status(AgentStatus::Idle)))
        ));
    }

    fn unnamed_get_state(id: &str, session_file: &str) -> RpcRecord {
        record(serde_json::json!({
            "type":"response", "id":id, "command":"get_state", "success":true,
            "data":{
                "sessionId":"sess-1",
                "sessionFile":session_file,
                "isStreaming":false,
                "model":{"provider":"openai","id":"gpt-5"}
            }
        }))
    }

    fn title_event(output: &AdapterOutput) -> Option<&String> {
        output.events.iter().find_map(|event| match event {
            AgentEvent::Session(SessionEvent::Title(title)) => Some(title),
            _ => None,
        })
    }

    #[test]
    fn first_user_message_becomes_the_status_bar_title() {
        let mut adapter = PiAdapter::new(".", "sessions");
        let attached = adapter.record(unnamed_get_state("s1", "sessions/a.jsonl"));
        assert!(matches!(
            attached.events.first(),
            Some(AgentEvent::Session(SessionEvent::Attached(attached)))
                if attached.title.is_none()
        ));

        // Resuming an unnamed session: the snapshot's first user message is
        // the title the session list already shows.
        let snapshot = adapter.record(record(serde_json::json!({
            "type":"response", "id":"m1", "command":"get_messages", "success":true,
            "data":{"messages":[
                {"role":"assistant","content":"hello"},
                {"role":"user","content":"  Fix the   login bug  "}
            ]}
        })));
        assert_eq!(
            title_event(&snapshot),
            Some(&"Fix the login bug".to_owned())
        );

        // An explicit rename through a same-session refresh wins over the
        // first-message fallback.
        let renamed = adapter.record(get_state_record("s2", "sessions/a.jsonl"));
        assert_eq!(title_event(&renamed), Some(&"Old".to_owned()));
        assert!(matches!(
            renamed.events.first(),
            Some(AgentEvent::Session(SessionEvent::Status(_)))
        ));
    }
}
