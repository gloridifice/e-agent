use std::{
    collections::HashMap,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use e_runtime::{
    agent::{
        timeline::LifecycleOutcome, ActivityState, TimelineFact, ToolActivity, ToolCapability,
    },
    shared_session::ToolStatus,
    usage_stats::{Call, CallKind, Group, Route, Totals, Turn},
    BackendId,
};

const MAX_CALLS: usize = 64;

pub(super) struct Capture {
    started: Instant,
    started_ms: i64,
    ended: Option<u64>,
    route: Route,
    last_model: Option<Route>,
    model_start: Option<u64>,
    tools: HashMap<String, usize>,
    calls: Vec<Observed>,
    partial: bool,
    seen_model: bool,
    response: Option<Response>,
    price: Option<u64>,
}

struct Response {
    route: Route,
    duration: Option<u64>,
    status: ToolStatus,
}

struct Observed {
    at: Option<u64>,
    route: Route,
    call: Call,
}

impl Capture {
    pub(super) fn new(agent: BackendId, model: Option<&super::storage::UsedModel>) -> Self {
        let started_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|t| i64::try_from(t.as_millis()).ok())
            .unwrap_or_default();
        Self {
            started: Instant::now(),
            started_ms,
            ended: None,
            route: model.map_or_else(
                || route(agent, None, None),
                |m| route(agent, Some(&m.provider), Some(&m.model)),
            ),
            last_model: None,
            model_start: None,
            tools: HashMap::new(),
            calls: Vec::new(),
            partial: false,
            seen_model: false,
            response: None,
            price: None,
        }
    }

    pub(super) fn observe(&mut self, fact: &TimelineFact) {
        if self.ended.is_some() {
            return;
        }
        let now = self.elapsed();
        let fact = match fact {
            TimelineFact::ToolSnapshot { fact, .. } => fact.as_ref(),
            fact => fact,
        };
        match fact {
            TimelineFact::RunFinished => {
                self.ended.get_or_insert(now);
            }
            TimelineFact::TurnStart if self.route.agent == BackendId::Pi => {
                self.partial |= self.model_start.replace(now).is_some();
                self.response = None;
                self.price = None;
            }
            TimelineFact::ResponseMetrics {
                duration_ms,
                outcome,
                provider,
                model,
            } if self.model_start.is_some() => {
                let actual = route(self.route.agent, provider.as_deref(), model.as_deref());
                self.response = Some(Response {
                    route: if actual.model.is_empty() {
                        self.route.clone()
                    } else {
                        actual
                    },
                    duration: *duration_ms,
                    status: match outcome {
                        Some(LifecycleOutcome::Success) => ToolStatus::Completed,
                        Some(LifecycleOutcome::Failure) => ToolStatus::Failed,
                        Some(LifecycleOutcome::Cancelled) => ToolStatus::Cancelled,
                        None => ToolStatus::Unknown,
                    },
                });
            }
            TimelineFact::UsageCost { usd_nanos } if self.model_start.is_some() => {
                // Some Pi routes use zero-filled prices when no tariff is reported.
                self.price = (*usd_nanos > 0).then_some(*usd_nanos);
            }
            TimelineFact::AssistantMessage { usage, .. } if self.route.agent == BackendId::Pi => {
                let Some(at) = self.model_start.take() else {
                    return;
                };
                let Some(response) = self.response.take() else {
                    self.partial = true;
                    return;
                };
                if self.full() {
                    return;
                }
                self.seen_model = true;
                self.last_model = Some(response.route.clone());
                let from = response
                    .duration
                    .filter(|ms| *ms <= now - at)
                    .map_or(at, |ms| now - ms);
                self.calls.push(Observed {
                    at: Some(from),
                    route: response.route.clone(),
                    call: Call {
                        kind: CallKind::Model {
                            route: response.route,
                            tokens: usage.filter(|t| {
                                response.status == ToolStatus::Completed
                                    || [
                                        t.input_tokens,
                                        t.output_tokens,
                                        t.cache_read_tokens,
                                        t.cache_write_tokens,
                                    ]
                                    .into_iter()
                                    .any(|n| n > 0)
                            }),
                            cost_nanos: self.price.take(),
                        },
                        interval: Some([from, now]),
                        outcome: response.status,
                    },
                });
            }
            TimelineFact::ToolCall(call) => self.tool(call, now),
            TimelineFact::ToolResult {
                activity_id, state, ..
            } => {
                if let Some(index) = self.tools.get(activity_id).copied() {
                    self.finish_tool(index, *state, now);
                }
            }
            _ => {}
        }
    }

    fn elapsed(&self) -> u64 {
        self.started
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    fn full(&mut self) -> bool {
        let full = self.calls.len() >= MAX_CALLS;
        self.partial |= full;
        full
    }

    fn tool(&mut self, call: &ToolActivity, now: u64) {
        if let Some(index) = self.tools.get(&call.id).copied() {
            self.finish_tool(index, call.state, now);
            return;
        }
        if call.metadata.as_ref().is_some_and(|m| m.history_lookup) {
            return;
        }
        if call.id.is_empty() || call.id.len() > 256 {
            self.partial = true;
            return;
        }
        if self.full() {
            return;
        }
        let name = match &call.capability {
            ToolCapability::Read => "Read",
            ToolCapability::SkillRead => "Skill",
            ToolCapability::View => "View",
            ToolCapability::Edit | ToolCapability::Insert | ToolCapability::Replace => "Edit",
            ToolCapability::Search => "Search",
            ToolCapability::Command => "Command",
            ToolCapability::Create => "Write",
            ToolCapability::Custom { name, .. } if safe_name(name) => name,
            _ => "Tool",
        };
        let index = self.calls.len();
        self.tools.insert(call.id.clone(), index);
        self.calls.push(Observed {
            at: (call.state == ActivityState::Running).then_some(now),
            route: self.last_model.as_ref().unwrap_or(&self.route).clone(),
            call: Call {
                kind: CallKind::Tool { name: name.into() },
                interval: None,
                outcome: ToolStatus::Started,
            },
        });
        self.finish_tool(index, call.state, now);
    }

    fn finish_tool(&mut self, index: usize, state: ActivityState, now: u64) {
        let observed = &mut self.calls[index];
        if observed.call.outcome != ToolStatus::Started {
            return;
        }
        observed.call.outcome = match state {
            ActivityState::Waiting => return,
            ActivityState::Running => {
                observed.at.get_or_insert(now);
                return;
            }
            ActivityState::Success => ToolStatus::Completed,
            ActivityState::Failure => ToolStatus::Failed,
            ActivityState::Cancelled => ToolStatus::Cancelled,
        };
        observed.call.interval = observed.at.map(|at| [at, now]);
    }

    pub(super) fn finish(mut self) -> (Turn, Vec<Call>) {
        let end = self.ended.unwrap_or_else(|| self.elapsed());
        self.partial |=
            self.model_start.is_some() || self.calls.iter().any(|c| c.call.interval.is_none());
        self.calls.sort_by_key(|c| c.at);
        let mut totals = HashMap::<Route, Totals>::new();
        for observed in &self.calls {
            if let CallKind::Model {
                route,
                tokens,
                cost_nanos,
            } = &observed.call.kind
            {
                totals
                    .entry(route.clone())
                    .or_default()
                    .observe_model_call(*tokens, *cost_nanos);
            }
        }
        if !self.seen_model {
            totals
                .entry(self.route.clone())
                .or_default()
                .mark_model_partial();
        } else if self.partial {
            for total in totals.values_mut() {
                total.mark_model_partial();
            }
        }
        let mut points = vec![0, end];
        for [a, b] in self
            .calls
            .iter()
            .filter_map(|c| c.call.interval)
            .filter(|[_, b]| *b <= end)
        {
            points.extend([a, b]);
        }
        points.sort_unstable();
        points.dedup();
        let unattributed = if totals.len() > 1 {
            route(self.route.agent, None, None)
        } else {
            self.last_model.as_ref().unwrap_or(&self.route).clone()
        };
        let (mut model_ms, mut tool_ms, mut other_ms) = (0, 0, 0);
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let mut active = self
                .calls
                .iter()
                .filter(|c| c.call.interval.is_some_and(|[s, e]| s <= a && e >= b));
            let model = active
                .clone()
                .find(|c| matches!(c.call.kind, CallKind::Model { .. }));
            let tool = active.find(|c| matches!(c.call.kind, CallKind::Tool { .. }));
            let ms = b - a;
            let (route, sum) = if let Some(t) = tool {
                (&t.route, &mut tool_ms)
            } else if let Some(m) = model {
                (&m.route, &mut model_ms)
            } else {
                (&unattributed, &mut other_ms)
            };
            *sum += ms;
            totals
                .entry(route.clone())
                .or_default()
                .elapsed_ms
                .observe(Some(ms));
        }
        if end == 0 {
            totals
                .entry(self.route.clone())
                .or_default()
                .elapsed_ms
                .observe(Some(0));
        }
        let groups = totals
            .into_iter()
            .map(|(route, totals)| Group { route, totals })
            .collect();
        let calls = self.calls.into_iter().map(|c| c.call).collect();
        (
            Turn {
                started_ms: self.started_ms,
                groups,
                model_ms: self.seen_model.then_some(model_ms),
                tool_ms: Some(tool_ms),
                other_ms: Some(other_ms),
                partial_activity: self.partial || !self.seen_model,
            },
            calls,
        )
    }
}

fn route(agent: BackendId, provider: Option<&str>, model: Option<&str>) -> Route {
    let id = |part: Option<&str>| {
        part.filter(|p| p.len() <= 128 && !p.chars().any(char::is_control))
            .unwrap_or_default()
            .to_owned()
    };
    Route {
        agent,
        provider: id(provider),
        model: id(model),
    }
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
