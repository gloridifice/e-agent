//! Owned semantic agent requests.

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuestionAnswer {
    pub id: String,
    pub selected: Vec<String>,
    pub custom: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptImage {
    pub media_type: String,
    pub data: Vec<u8>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptPart {
    Text(String),
    Image(PromptImage),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PromptInput {
    pub parts: Vec<PromptPart>,
}

impl From<String> for PromptInput {
    fn from(text: String) -> Self {
        Self::text(text)
    }
}

impl From<&str> for PromptInput {
    fn from(text: &str) -> Self {
        Self::text(text)
    }
}

impl PartialEq<&str> for PromptInput {
    fn eq(&self, other: &&str) -> bool {
        self.plain_text() == Some(*other)
    }
}

impl PromptInput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            parts: vec![PromptPart::Text(text.into())],
        }
    }

    pub fn plain_text(&self) -> Option<&str> {
        match self.parts.as_slice() {
            [PromptPart::Text(text)] => Some(text),
            _ => None,
        }
    }

    pub fn provider_text(&self) -> Option<std::borrow::Cow<'_, str>> {
        self.plain_text().map(crate::reply_citations::provider_text)
    }

    pub fn skill_name(&self) -> Option<&str> {
        self.skill_invocation().map(|(name, _)| name)
    }

    pub fn skill_invocation(&self) -> Option<(&str, &str)> {
        let text = self.plain_text()?.trim_start();
        let invocation = text
            .strip_prefix("/skill:")
            .or_else(|| text.strip_prefix("/skill "))?
            .trim_start();
        let split = invocation
            .find(char::is_whitespace)
            .unwrap_or(invocation.len());
        let name = &invocation[..split];
        (!name.is_empty()).then(|| (name, invocation[split..].trim_start()))
    }

    pub fn has_images(&self) -> bool {
        self.parts
            .iter()
            .any(|part| matches!(part, PromptPart::Image(_)))
    }

    pub fn is_empty(&self) -> bool {
        self.parts.iter().all(|part| match part {
            PromptPart::Text(text) => text.is_empty(),
            PromptPart::Image(_) => false,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum AgentRequest {
    GenerateText {
        id: u64,
        instruction: String,
        text: String,
        max_tokens: u32,
    },
    Record {
        record_id: u64,
        request: Box<AgentRequest>,
    },
    Input {
        prompt: PromptInput,
    },
    Steer {
        prompt: PromptInput,
    },
    ClearAsap,
    NewInput {
        mode: String,
        prompt: PromptInput,
    },
    Command {
        line: String,
        images: Vec<PromptImage>,
    },
    Interrupt,
    Attach {
        session_id: String,
    },
    ListSessions,
    ApprovalAnswer {
        id: String,
        allow: bool,
    },
    DecideApproval {
        key: crate::ApprovalKey,
        decision: crate::ApprovalDecision,
    },
    AnswerQuestions {
        request_id: String,
        answers: Vec<QuestionAnswer>,
    },
    CancelQuestions {
        request_id: String,
    },
    History {
        before_sequence: u64,
        limit: usize,
    },
    Mcp(crate::mcp::McpRequest),
    ModelGet,
    CapturePromptState {
        record_id: u64,
    },
    ModelSet {
        provider: String,
        model: String,
        reasoning_effort: Option<String>,
    },
    Ping,
}

impl AgentRequest {
    pub fn unwrapped(&self) -> &Self {
        match self {
            Self::Record { request, .. } => request.unwrapped(),
            request => request,
        }
    }
}

impl std::fmt::Debug for AgentRequest {
    /// Names the variant so requests stay diagnosable, and never formats a
    /// credential or provider answer.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Record { record_id, request } => formatter
                .debug_struct("Record")
                .field("record_id", record_id)
                .field("request", request)
                .finish(),
            Self::Input { prompt } => formatter.debug_tuple("Input").field(prompt).finish(),
            Self::Steer { prompt } => formatter.debug_tuple("Steer").field(prompt).finish(),
            Self::ClearAsap => formatter.write_str("ClearAsap"),
            Self::GenerateText { .. } => formatter.write_str("GenerateText"),
            Self::NewInput { mode, prompt } => formatter
                .debug_struct("NewInput")
                .field("mode", mode)
                .field("prompt", prompt)
                .finish(),
            Self::Command { line, images } => formatter
                .debug_struct("Command")
                .field("line", line)
                .field("images", &images.len())
                .finish(),
            Self::Interrupt => formatter.write_str("Interrupt"),
            Self::Attach { session_id } => formatter
                .debug_struct("Attach")
                .field("session_id", session_id)
                .finish(),
            Self::ListSessions => formatter.write_str("ListSessions"),
            Self::DecideApproval { key, decision } => formatter
                .debug_struct("DecideApproval")
                .field("key", key)
                .field("decision", decision)
                .finish(),
            Self::ApprovalAnswer { id, allow } => formatter
                .debug_struct("ApprovalAnswer")
                .field("id", id)
                .field("allow", allow)
                .finish(),
            Self::AnswerQuestions {
                request_id,
                answers,
            } => formatter
                .debug_struct("AnswerQuestions")
                .field("request_id", request_id)
                .field("answers", &answers.len())
                .finish(),
            Self::CancelQuestions { request_id } => formatter
                .debug_struct("CancelQuestions")
                .field("request_id", request_id)
                .finish(),
            Self::History {
                before_sequence,
                limit,
            } => formatter
                .debug_struct("History")
                .field("before_sequence", before_sequence)
                .field("limit", limit)
                .finish(),
            Self::Mcp(request) => formatter.debug_tuple("Mcp").field(request).finish(),
            Self::ModelGet => formatter.write_str("ModelGet"),
            Self::CapturePromptState { record_id } => formatter
                .debug_tuple("CapturePromptState")
                .field(record_id)
                .finish(),
            Self::ModelSet {
                provider,
                model,
                reasoning_effort,
            } => formatter
                .debug_struct("ModelSet")
                .field("provider", provider)
                .field("model", model)
                .field("reasoning_effort", reasoning_effort)
                .finish(),
            Self::Ping => formatter.write_str("Ping"),
        }
    }
}
