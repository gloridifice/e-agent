use e_runtime::{
    agent::{InteractionEvent, Question, QuestionOption, ToolCapability},
    ApprovalKey,
};

use super::*;
use crate::protocol::{extension_ui_request, ExtensionUiResponse};

pub(super) const CONFIRM: Handler<Pi, Confirmation> = Handler {
    start: confirm,
    register: |_| {},
};
pub(super) const ANSWER: Handler<Pi, Answers> = Handler {
    start: answer,
    register: |_| {},
};
pub(super) const CANCEL: Handler<Pi, CancelQuestions> = Handler {
    start: cancel,
    register: |_| {},
};

#[derive(Default)]
pub(super) struct State {
    pending: Option<Pending>,
    deadlines: Option<tokio::sync::watch::Sender<Option<Instant>>>,
    retired: std::collections::VecDeque<DecisionKey>,
    serial: u64,
    refusals: std::collections::HashMap<u64, RefusalFrame>,
}
struct RefusalFrame {
    id: String,
    confirm: bool,
    owner: Option<DecisionKey>,
}
struct Pending {
    key: DecisionKey,
    session: String,
    due: Option<Instant>,
    options: Vec<String>,
    answer: Option<Attempt>,
}

pub(super) fn identity(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

pub(super) fn refusal_id(record: &RpcRecord) -> Result<&str> {
    record
        .string("id")
        .filter(|id| identity(id))
        .ok_or_else(uncertain)
}

pub(super) fn encode_refusal(id: String, confirm: bool) -> Result<Vec<u8>> {
    encode(
        id,
        if confirm {
            ExtensionUiResponse::Confirmed { confirmed: false }
        } else {
            ExtensionUiResponse::Cancelled { cancelled: true }
        },
    )
}

pub(super) fn encode(id: String, response: ExtensionUiResponse) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(&RpcCommand::ExtensionUiResponse { id, response })
        .map_err(|_| stale())?;
    bytes.push(b'\n');
    if bytes.len() > MAX_FRAME {
        return Err(stale());
    }
    Ok(bytes)
}

impl State {
    pub fn deadlines(&mut self) -> tokio::sync::watch::Receiver<Option<Instant>> {
        let (tx, rx) = tokio::sync::watch::channel(None);
        self.deadlines = Some(tx);
        rx
    }
    pub fn expire(&mut self) -> Effects {
        match self.pending.as_ref() {
            Some(p) if p.due.is_some_and(|due| due <= Instant::now()) => self.retire(p.key.owner),
            _ => vec![],
        }
    }
    pub fn tracks(&self, id: Option<&str>) -> bool {
        id.is_some_and(|id| {
            self.pending.as_ref().is_some_and(|p| p.key.request == id)
                || self.refusals.values().any(|pending| pending.id == id)
                || self.retired.iter().any(|key| key.request == id)
        })
    }

    pub fn refuse(&mut self, record: &RpcRecord) -> Result<Effects> {
        let id = refusal_id(record)?;
        // An ambiguous duplicate cannot safely be answered, not even negatively.
        if self.tracks(Some(id)) {
            return Err(uncertain());
        }
        let token = self.queue_refusal(RefusalFrame {
            id: id.to_owned(),
            confirm: record.string("method") == Some("confirm"),
            owner: None,
        })?;
        Ok(vec![Effect::RefuseReverse {
            token,
            deadline: Instant::now() + Duration::from_secs(10),
        }])
    }

    fn queue_refusal(&mut self, frame: RefusalFrame) -> Result<u64> {
        if self.refusals.len() >= e_runtime::CONTROL_CAPACITY {
            return Err(uncertain());
        }
        self.serial = self.serial.checked_add(1).ok_or_else(uncertain)?;
        self.refusals.insert(self.serial, frame);
        Ok(self.serial)
    }

    pub fn stop_refusal(&mut self, owner: Attempt, session: &str) -> Result<Option<u64>> {
        let Some(p) = self
            .pending
            .as_ref()
            .filter(|p| p.key.owner == owner && self.matches(&p.key, session))
        else {
            return Ok(None);
        };
        self.queue_refusal(RefusalFrame {
            id: p.key.request.clone(),
            confirm: p.key.kind == DecisionKind::Confirmation,
            owner: Some(p.key.clone()),
        })
        .map(Some)
    }

    pub fn take_refusal(&mut self, token: u64, session: &str) -> Result<Option<Vec<u8>>> {
        let Some(frame) = self.refusals.remove(&token) else {
            return Ok(None);
        };
        if frame
            .owner
            .as_ref()
            .is_some_and(|key| !self.matches(key, session))
        {
            return Ok(None);
        }
        encode_refusal(frame.id, frame.confirm).map(Some)
    }

    pub fn open(
        &mut self,
        owner: Attempt,
        session: &str,
        display_session: &str,
        record: &RpcRecord,
        shared: bool,
    ) -> Result<Effects> {
        let mut effects = self.expire();
        let Some(request) = extension_ui_request(record)
            .ok()
            .filter(|r| identity(&r.id))
        else {
            if shared {
                return Err(uncertain());
            }
            effects.extend(self.refuse(record)?);
            return Ok(effects);
        };
        let displayable = |text: &str| {
            text.len() <= 4096
                && !text
                    .chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
        };
        let confirmation = request.method == "confirm";
        let select = request.method == "select";
        let valid =
            (confirmation || select || matches!(request.method.as_str(), "input" | "editor"))
                && [
                    &request.title,
                    &request.message,
                    &request.placeholder,
                    &request.prefill,
                ]
                .iter()
                .all(|text| text.as_deref().is_none_or(displayable))
                && (!confirmation
                    || request
                        .title
                        .as_deref()
                        .is_some_and(|title| !title.trim().is_empty() && !title.contains('\n')))
                && (!select
                    || (!request.options.is_empty()
                        && request.options.len() <= 32
                        && request.options.iter().enumerate().all(|(i, option)| {
                            displayable(option)
                                && !option.trim().is_empty()
                                && !option.contains('\n')
                                && !request.options[..i].contains(option)
                        })));
        let due = match record.field("timeout") {
            None | Some(Value::Null) => Some(None),
            Some(value) => value.as_f64().and_then(|ms| {
                if ms == 0.0 {
                    Some(None)
                } else if (1.0..=2147483647.0).contains(&ms) {
                    Some(Some(Instant::now() + Duration::from_millis(ms as u64)))
                } else {
                    None
                }
            }),
        };
        let Some(due) = due.filter(|_| valid) else {
            if shared {
                return Err(uncertain());
            }
            effects.extend(self.refuse(record)?);
            return Ok(effects);
        };
        if let Some(pending) = &self.pending {
            if pending.answer.is_some() {
                let owner = pending.key.owner;
                effects.extend(self.retire(owner));
            } else {
                effects.extend(self.refuse(record)?);
                return Ok(effects);
            }
        }
        let key = DecisionKey {
            owner,
            kind: if confirmation {
                DecisionKind::Confirmation
            } else {
                DecisionKind::Questions
            },
            request: request.id.clone(),
        };
        let event = if confirmation {
            InteractionEvent::Approval {
                id: request.id,
                capability: ToolCapability::Generic,
                label: request.title.unwrap_or_default(),
                reason: request.message.unwrap_or_default(),
                review: None,
            }
        } else {
            InteractionEvent::Question {
                request_id: request.id,
                session_id: display_session.to_owned(),
                questions: vec![Question {
                    id: "value".into(),
                    question: [
                        request.message,
                        request.placeholder,
                        request.prefill,
                        request.title.clone(),
                    ]
                    .into_iter()
                    .flatten()
                    .find(|text| !text.trim().is_empty())
                    .unwrap_or_default(),
                    header: request.title,
                    options: select.then(|| {
                        request
                            .options
                            .iter()
                            .map(|label| QuestionOption {
                                label: label.clone(),
                                description: None,
                                recommended: false,
                            })
                            .collect()
                    }),
                    multi_select: false,
                    allow_other: false,
                }],
                follow_up: false,
            }
        };
        if let Some(tx) = &self.deadlines {
            tx.send_replace(due);
        }
        self.pending = Some(Pending {
            key: key.clone(),
            session: session.to_owned(),
            due,
            options: request.options,
            answer: None,
        });
        effects.extend([
            Effect::Open(key),
            Effect::Project(owner, agent(AgentEvent::Interaction(event))),
        ]);
        Ok(effects)
    }

    pub fn retire(&mut self, owner: Attempt) -> Effects {
        if self.pending.as_ref().is_none_or(|p| p.key.owner != owner) {
            return vec![];
        }
        let pending = self.pending.take().unwrap();
        let key = pending.key;
        // The stream can observe terminal evidence before the writer reports flush.
        if pending.answer.is_some() {
            if self.retired.len() >= e_runtime::CONTROL_CAPACITY {
                self.retired.pop_front();
            }
            self.retired.push_back(key.clone());
        }
        vec![
            Effect::Close(key.clone()),
            Effect::Project(owner, agent(AgentEvent::Interaction(resolved(&key)))),
        ]
    }

    pub fn matches(&self, key: &DecisionKey, session: &str) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            &p.key == key && p.session == session && p.due.is_none_or(|d| d > Instant::now())
        })
    }

    pub fn permits(&self, attempt: Attempt, session: &str) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.answer == Some(attempt) && self.matches(&p.key, session))
    }

    pub fn written(&mut self, key: &DecisionKey) -> Result<Vec<InteractionEvent>> {
        if self.pending.as_ref().is_none_or(|p| p.key != *key) {
            if let Some(index) = self.retired.iter().position(|pending| pending == key) {
                self.retired.remove(index);
                return Ok(vec![]);
            }
            return Err(uncertain());
        }
        self.pending = None;
        Ok(vec![resolved(key)])
    }
}

fn resolved(key: &DecisionKey) -> InteractionEvent {
    match key.kind {
        DecisionKind::Confirmation => InteractionEvent::ApprovalWithdrawn {
            key: ApprovalKey {
                binding: key.owner.binding,
                request_id: key.request.clone(),
            },
        },
        _ => InteractionEvent::QuestionResolved {
            request_id: key.request.clone(),
            outcome: "closed".into(),
        },
    }
}

fn confirm(
    _: Context<Pi>,
    lease: OpLease<Pi, Confirmation>,
    Confirmation(_, confirmed): Confirmation,
) -> Workflow {
    reply(lease, move |_| {
        Ok(ExtensionUiResponse::Confirmed { confirmed })
    })
}
fn cancel(_: Context<Pi>, lease: OpLease<Pi, CancelQuestions>, _: CancelQuestions) -> Workflow {
    reply(lease, |_| {
        Ok(ExtensionUiResponse::Cancelled { cancelled: true })
    })
}
fn answer(_: Context<Pi>, lease: OpLease<Pi, Answers>, Answers(_, answers): Answers) -> Workflow {
    reply(lease, move |options| {
        let [answer] = answers.as_slice() else {
            return Err(stale());
        };
        if answer.id != "value" {
            return Err(stale());
        }
        let value = match (answer.custom.as_deref(), answer.selected.as_slice()) {
            (Some(value), []) if options.is_empty() => value,
            (None, [value]) if options.contains(value) => value,
            _ => return Err(stale()),
        };
        if value.is_empty() || value.len() > 4096 {
            return Err(stale());
        }
        Ok(ExtensionUiResponse::Value {
            value: value.to_owned(),
        })
    })
}
fn reply<Q: Send + 'static>(
    lease: OpLease<Pi, Q>,
    response: impl FnOnce(&[String]) -> Result<ExtensionUiResponse> + Send + 'static,
) -> Workflow {
    Box::pin(async move {
        let result = lease.decision().and_then(|key| {
            lease.transition(|d| {
                let DomainState::Reverse(state) = d.feature else {
                    return Err(stale());
                };
                if !state.matches(&key, &d.wire.session) {
                    return Err(stale());
                }
                let pending = state.pending.as_mut().ok_or_else(stale)?;
                let bytes = encode(key.request, response(&pending.options)?)?;
                pending.answer = Some(lease.key());
                Ok((
                    bytes,
                    pending
                        .due
                        .unwrap_or_else(|| Instant::now() + Duration::from_secs(10))
                        .min(Instant::now() + Duration::from_secs(10)),
                ))
            })?
        });
        match result {
            Ok((bytes, deadline)) => lease.reply_once(bytes, deadline).await,
            Err(error) => lease.fail(error),
        }
    })
}
