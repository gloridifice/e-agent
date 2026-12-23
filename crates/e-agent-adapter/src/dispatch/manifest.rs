use super::*;
use e_runtime::{
    agent::ModelSelection, mcp::McpRequest as M, shared_session::NativeControl as N,
    AgentRequest as A, ApprovalDecision, ApprovalKey, HistoryExportRequest, HostToolResponse,
    PromptImage, PromptInput, QuestionAnswer, RuntimeCommand as R,
};
use std::path::PathBuf;

pub struct Prompt(pub PromptInput);
pub struct Interrupt;
pub struct Steer(pub PromptInput);
pub struct Withdraw {
    pub target: OperationId,
    pub approved_group: bool,
}
pub struct ClearAsap;
pub struct ModelGet;
pub struct ModelSet(pub ModelSelection);
pub struct Ping;
pub struct Capture(pub u64);
pub struct Command {
    pub line: String,
    pub images: Vec<PromptImage>,
}
pub struct Compact(pub String);
pub struct CompactionRoute(pub Option<(String, String)>);
pub struct Reload;
pub struct ToolDecision(pub ApprovalKey, pub ApprovalDecision);
pub struct Confirmation(pub String, pub bool);
pub struct Answers(pub String, pub Vec<QuestionAnswer>);
pub struct CancelQuestions(pub String);
pub struct Generate {
    pub id: u64,
    pub instruction: String,
    pub text: String,
    pub max_tokens: u32,
}
pub struct History(pub u64, pub usize);
pub struct Branch(pub PathBuf, pub Option<String>);
pub struct Attach(pub String);
pub struct ListSessions;
pub struct NewInput(pub String, pub PromptInput);
pub struct McpGet(pub String);
pub struct McpSave {
    pub id: String,
    pub server: String,
    pub revision: String,
    pub patch: e_runtime::mcp::McpPatch,
}
pub struct McpAction(pub String, pub String, pub e_runtime::mcp::McpOperation);
pub struct McpReload(pub String);
pub enum Continuation {
    OpenUrl(String, String),
    Reply(String, String, String),
    Cancel(String),
}

pub struct Handler<P: Protocol, Q> {
    pub start: fn(Context<P>, OpLease<P, Q>, Q) -> Workflow,
    pub register: fn(&mut Hooks<P>),
}
/// A bounded binding-local read. No lease, mutable domain or native exchange.
pub trait LocalSnapshot<Q>: Protocol {
    fn snapshot(state: &Self::State) -> Fact;
}
impl<P: LocalSnapshot<Q>, Q: Send + 'static> Handler<P, Q> {
    pub fn snapshot() -> Self {
        Self {
            register: |hooks| hooks.snapshot = true,
            start: |_, lease, _| Box::pin(async move { lease.finish_snapshot(P::snapshot) }),
        }
    }
}
/// An exclusively local command slot. Unqualified input never enters a foreground lease.
pub trait LocalCommandSnapshot: Protocol {
    fn qualifies(command: &Command) -> bool;
    fn read_command(state: &Self::State, operation: OperationId, command: Command) -> Fact;
}
impl<P: LocalCommandSnapshot> Handler<P, Command> {
    pub fn command_snapshot() -> Self {
        Self {
            register: |hooks| hooks.command_snapshot = Some(P::qualifies),
            start: |_, lease, command| {
                Box::pin(async move {
                    let id = lease.key().operation;
                    lease.finish_snapshot(|state| P::read_command(state, id, command))
                })
            },
        }
    }
}
/// A Record narrows the body, but is never a second dispatch or a second lease.
pub type RecordGuard<P> = fn(&<P as Protocol>::State, u64, Slot) -> bool;
pub struct FeatureSlots<P: Protocol> {
    pub prompt: Handler<P, Prompt>,
    pub interrupt: Handler<P, Interrupt>,
    pub steering: Feature<Handler<P, Steer>>,
    pub withdrawal: Feature<Handler<P, Withdraw>>,
    pub clear_asap: Feature<Handler<P, ClearAsap>>,
    pub model_get: Feature<Handler<P, ModelGet>>,
    pub model_set: Feature<Handler<P, ModelSet>>,
    pub ping: Feature<Handler<P, Ping>>,
    pub capture_prompt_state: Feature<Handler<P, Capture>>,
    pub record: Feature<RecordGuard<P>>,
    pub command: Feature<Handler<P, Command>>,
    pub compact: Feature<Handler<P, Compact>>,
    pub compaction_route: Feature<Handler<P, CompactionRoute>>,
    pub reload: Feature<Handler<P, Reload>>,
    pub decide_approval: Feature<Handler<P, ToolDecision>>,
    pub approval_answer: Feature<Handler<P, Confirmation>>,
    pub answer_questions: Feature<Handler<P, Answers>>,
    pub cancel_questions: Feature<Handler<P, CancelQuestions>>,
    pub mcp: McpSlots<P>,
    pub generate_text: Feature<Handler<P, Generate>>,
    pub history: Feature<Handler<P, History>>,
    pub export_history: Feature<Handler<P, HistoryExportRequest>>,
    pub prepare_branch: Feature<Handler<P, Branch>>,
    pub attach: Feature<Handler<P, Attach>>,
    pub list_sessions: Feature<Handler<P, ListSessions>>,
    pub new_input: Feature<Handler<P, NewInput>>,
    pub host_tool_response: Feature<Handler<P, HostToolResponse>>,
}
pub struct McpSlots<P: Protocol> {
    pub get: Feature<Handler<P, McpGet>>,
    pub save: Feature<Handler<P, McpSave>>,
    pub action: Feature<Handler<P, McpAction>>,
    pub reload: Feature<Handler<P, McpReload>>,
    pub continuation: Feature<Handler<P, Continuation>>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Prompt,
    Interrupt,
    Steer,
    Withdraw,
    ClearAsap,
    ModelGet,
    ModelSet,
    Ping,
    Capture,
    Command,
    Compact,
    CompactionRoute,
    Reload,
    ToolDecision,
    Confirmation,
    Answers,
    CancelQuestions,
    McpGet,
    McpSave,
    McpAction,
    McpReload,
    Continuation,
    Generate,
    History,
    ExportHistory,
    Branch,
    Attach,
    ListSessions,
    NewInput,
    HostToolResponse,
}
pub struct Features<P: Protocol> {
    slots: FeatureSlots<P>,
    pub(super) routes: Routes<P>,
}
type Start<P> = Box<dyn FnOnce(Context<P>, Owner, Option<u64>) -> Workflow + Send>;
pub(super) struct Plan<P: Protocol> {
    pub slot: Slot,
    pub class: Class,
    pub record: Option<u64>,
    pub start: Start<P>,
}
fn plan<P: Protocol, Q: Send + 'static>(
    handler: &Handler<P, Q>,
    slot: Slot,
    class: Class,
    request: Q,
) -> Plan<P> {
    let start = handler.start;
    Plan {
        slot,
        class,
        record: None,
        start: Box::new(move |ctx, owner, record| {
            start(ctx.clone(), OpLease::new(ctx, owner, record), request)
        }),
    }
}
fn resolve<T>(slot: &Feature<T>) -> std::result::Result<&T, Refusal> {
    match slot {
        Feature::Supported(h) => Ok(h),
        Feature::Unsupported => Err(Refusal::Unsupported),
    }
}
impl<P: Protocol> Features<P> {
    pub fn try_new(slots: FeatureSlots<P>) -> Result<Self> {
        let FeatureSlots {
            prompt,
            interrupt,
            steering,
            withdrawal,
            clear_asap,
            model_get,
            model_set,
            ping,
            capture_prompt_state,
            record: _,
            command,
            compact,
            compaction_route,
            reload,
            decide_approval,
            approval_answer,
            answer_questions,
            cancel_questions,
            mcp:
                McpSlots {
                    get,
                    save,
                    action,
                    reload: mcp_reload,
                    continuation,
                },
            generate_text,
            history,
            export_history,
            prepare_branch,
            attach,
            list_sessions,
            new_input,
            host_tool_response,
        } = &slots;
        if matches!(
            (steering, withdrawal),
            (Feature::Unsupported, Feature::Supported(_))
        ) {
            return Err(invalid());
        }
        let mut routes = Routes::new();
        routes.install(Slot::Prompt, prompt.register)?;
        routes.install(Slot::Interrupt, interrupt.register)?;
        macro_rules! install {($($h:ident:$k:ident),*)=>{$(if let Feature::Supported(handler)=$h {routes.install(Slot::$k,handler.register)?;})*}}
        install!(steering:Steer,withdrawal:Withdraw,clear_asap:ClearAsap,model_get:ModelGet,model_set:ModelSet,ping:Ping,capture_prompt_state:Capture,command:Command,compact:Compact,compaction_route:CompactionRoute,reload:Reload,decide_approval:ToolDecision,approval_answer:Confirmation,answer_questions:Answers,cancel_questions:CancelQuestions,get:McpGet,save:McpSave,action:McpAction,mcp_reload:McpReload,continuation:Continuation,generate_text:Generate,history:History,export_history:ExportHistory,prepare_branch:Branch,attach:Attach,list_sessions:ListSessions,new_input:NewInput,host_tool_response:HostToolResponse);
        Ok(Self { slots, routes })
    }
    pub(super) fn record_allowed(&self, state: &P::State, record: Option<u64>, slot: Slot) -> bool {
        record.is_none_or(|id| resolve(&self.slots.record).is_ok_and(|f| f(state, id, slot)))
    }
    pub(super) fn select(
        &self,
        command: R,
        scope: Option<&Scope>,
    ) -> std::result::Result<Plan<P>, Refusal> {
        let s = &self.slots;
        let bad = || Refusal::Failed(invalid());
        let answer = |kind, request: &str| match scope {
            Some(Scope::Decision(key)) if key.kind == kind && key.request == request => {
                Ok(Class::Answer(key.clone()))
            }
            _ => Err(bad()),
        };
        let (command, record) = match command {
            R::Agent(A::Record { record_id, request }) => {
                resolve(&s.record)?;
                if !matches!(
                    *request,
                    A::Input { .. } | A::Steer { .. } | A::Command { .. } | A::NewInput { .. }
                ) {
                    return Err(bad());
                }
                (R::Agent(*request), Some(record_id))
            }
            other => (other, None),
        };
        use Class::{Foreground, Mutation, Query};
        use DecisionKind as D;
        macro_rules! op {
            ($slot:expr,$name:ident,$class:expr,$request:expr) => {
                plan(resolve(&$slot)?, Slot::$name, $class, $request)
            };
        }
        let mut p = match command {
            R::Agent(a) => match a {
                A::Input { prompt } => plan(&s.prompt, Slot::Prompt, Foreground, Prompt(prompt)),
                A::Interrupt => plan(&s.interrupt, Slot::Interrupt, Class::Stop, Interrupt),
                A::Record { .. } => return Err(bad()),
                A::Steer { prompt } => op!(s.steering, Steer, Class::Steer, Steer(prompt)),
                A::ClearAsap => op!(s.clear_asap, ClearAsap, Mutation, ClearAsap),
                A::ModelGet => op!(s.model_get, ModelGet, Query, ModelGet),
                A::ModelSet {
                    provider,
                    model,
                    reasoning_effort,
                } => op!(
                    s.model_set,
                    ModelSet,
                    Mutation,
                    ModelSet(ModelSelection {
                        provider,
                        model,
                        reasoning_effort
                    })
                ),
                A::Ping => op!(s.ping, Ping, Query, Ping),
                A::CapturePromptState { record_id } => {
                    op!(s.capture_prompt_state, Capture, Query, Capture(record_id))
                }
                A::NewInput { mode, prompt } => {
                    op!(s.new_input, NewInput, Foreground, NewInput(mode, prompt))
                }
                A::Command { line, images } => {
                    let handler = resolve(&s.command)?;
                    let request = Command { line, images };
                    let class = match self.routes.hooks[&Slot::Command].command_snapshot {
                        Some(qualifies) if record.is_none() && qualifies(&request) => {
                            Class::Snapshot
                        }
                        Some(_) => return Err(Refusal::Unsupported),
                        None => Foreground,
                    };
                    plan(handler, Slot::Command, class, request)
                }
                A::Attach { session_id } => op!(s.attach, Attach, Mutation, Attach(session_id)),
                A::ListSessions => op!(s.list_sessions, ListSessions, Query, ListSessions),
                A::ApprovalAnswer { id, allow } => op!(
                    s.approval_answer,
                    Confirmation,
                    answer(D::Confirmation, &id)?,
                    Confirmation(id, allow)
                ),
                A::DecideApproval { key, decision } => {
                    let Some(Scope::Decision(d)) = scope else {
                        return Err(bad());
                    };
                    if !matches!(d.kind, D::Tool | D::BackgroundTool)
                        || d.owner.binding != key.binding
                        || d.request != key.request_id
                    {
                        return Err(bad());
                    }
                    let class = Class::Answer(d.clone());
                    op!(
                        s.decide_approval,
                        ToolDecision,
                        class,
                        ToolDecision(key, decision)
                    )
                }
                A::AnswerQuestions {
                    request_id,
                    answers,
                } => op!(
                    s.answer_questions,
                    Answers,
                    answer(D::Questions, &request_id)?,
                    Answers(request_id, answers)
                ),
                A::CancelQuestions { request_id } => op!(
                    s.cancel_questions,
                    CancelQuestions,
                    answer(D::Questions, &request_id)?,
                    CancelQuestions(request_id)
                ),
                A::History {
                    before_sequence,
                    limit,
                } => op!(s.history, History, Query, History(before_sequence, limit)),
                A::GenerateText {
                    id,
                    instruction,
                    text,
                    max_tokens,
                } => op!(
                    s.generate_text,
                    Generate,
                    Class::Private,
                    Generate {
                        id,
                        instruction,
                        text,
                        max_tokens
                    }
                ),
                A::Mcp(m) => match m {
                    M::Get { id } => op!(s.mcp.get, McpGet, Query, McpGet(id)),
                    M::Reload { id } => op!(s.mcp.reload, McpReload, Mutation, McpReload(id)),
                    M::Save {
                        id,
                        server,
                        revision,
                        patch,
                    } => op!(
                        s.mcp.save,
                        McpSave,
                        Mutation,
                        McpSave {
                            id,
                            server,
                            revision,
                            patch
                        }
                    ),
                    M::Action {
                        id,
                        server,
                        operation,
                    } => op!(
                        s.mcp.action,
                        McpAction,
                        Mutation,
                        McpAction(id, server, operation)
                    ),
                    M::Cancel { id } => op!(
                        s.mcp.continuation,
                        Continuation,
                        match scope {
                            Some(Scope::Decision(key)) if key.kind == D::Mcp => {
                                Class::Answer(key.clone())
                            }
                            _ => return Err(bad()),
                        },
                        Continuation::Cancel(id)
                    ),
                    M::Reply {
                        id,
                        prompt_id,
                        value,
                    } => op!(
                        s.mcp.continuation,
                        Continuation,
                        answer(D::Mcp, &prompt_id)?,
                        Continuation::Reply(id, prompt_id, value)
                    ),
                    M::OpenUrl { id, url } => op!(
                        s.mcp.continuation,
                        Continuation,
                        answer(D::McpOpenUrl, &id)?,
                        Continuation::OpenUrl(id, url)
                    ),
                },
            },
            R::NativeControl(n) => {
                if scope != Some(&Scope::Control) {
                    return Err(bad());
                }
                match n {
                    N::Compact { instructions } => {
                        op!(s.compact, Compact, Class::Compaction, Compact(instructions))
                    }
                    N::SetCompactionModel { provider, model } => op!(
                        s.compaction_route,
                        CompactionRoute,
                        Mutation,
                        CompactionRoute(Some((provider, model)))
                    ),
                    N::ResetCompactionModel => op!(
                        s.compaction_route,
                        CompactionRoute,
                        Mutation,
                        CompactionRoute(None)
                    ),
                    N::Reload => op!(s.reload, Reload, Mutation, Reload),
                }
            }
            R::CancelSteer { target } => {
                let approved_group = match scope {
                    Some(Scope::Withdraw { target: t, group }) if *t == target => *group,
                    None => false,
                    _ => return Err(bad()),
                };
                op!(
                    s.withdrawal,
                    Withdraw,
                    Class::Withdraw(target),
                    Withdraw {
                        target,
                        approved_group
                    }
                )
            }
            R::HostToolResponse(r) => op!(
                s.host_tool_response,
                HostToolResponse,
                answer(D::HostTool, &r.call_id)?,
                r
            ),
            R::ExportHistory(r) => op!(s.export_history, ExportHistory, Query, r),
            R::PrepareBranch {
                directory,
                before_user,
            } => op!(
                s.prepare_branch,
                Branch,
                Mutation,
                Branch(directory, before_user)
            ),
        };
        if p.class == Query && self.routes.hooks[&p.slot].snapshot {
            p.class = Class::Snapshot;
        }
        p.record = record;
        Ok(p)
    }
}
