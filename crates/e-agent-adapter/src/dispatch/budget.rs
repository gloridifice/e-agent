use super::*;
use e_runtime::agent::{
    AgentEvent, ContentBlock, SessionEvent, TimelineEvent, TimelineFact, TimelineRecord,
    ToolActivity,
};
use e_runtime::{agent::InteractionEvent, tool_observation::OperandAvailability, ObservationGap};

pub(super) fn optional(fact: &Fact) -> bool {
    match fact.as_evidence() {
        Some(
            RuntimeEventKind::Retrying(_)
            | RuntimeEventKind::Agent(
                AgentEvent::Session(SessionEvent::Title(_) | SessionEvent::ExtensionStatus { .. })
                | AgentEvent::Interaction(InteractionEvent::Heartbeat),
            ),
        ) => true,
        Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))) => {
            matches!(
                record.fact,
                TimelineFact::AssistantChunk { usage: None, .. }
                    | TimelineFact::AwaitingModel
                    | TimelineFact::ToolPreparation { .. }
                    | TimelineFact::Custom { .. }
                    | TimelineFact::SessionTitle { .. }
                    | TimelineFact::RetryProgress { .. }
            )
        }
        _ => false,
    }
}

pub(super) fn essential(fact: &Fact) -> bool {
    match fact.as_evidence() {
        None => true,
        Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))) => {
            matches!(
                record.fact,
                TimelineFact::AssistantMessage { .. }
                    | TimelineFact::UserMessage { .. }
                    | TimelineFact::RunStarted
                    | TimelineFact::RunFinished
                    | TimelineFact::TurnEnd { .. }
                    | TimelineFact::UsageCost { .. }
                    | TimelineFact::ResponseMetrics { .. }
                    | TimelineFact::AssistantChunk { usage: Some(_), .. }
            )
        }
        Some(
            RuntimeEventKind::Agent(AgentEvent::Interaction(InteractionEvent::Heartbeat))
            | RuntimeEventKind::Retrying(_),
        ) => false,
        Some(
            RuntimeEventKind::Agent(AgentEvent::Interaction(_) | AgentEvent::Mcp(_))
            | RuntimeEventKind::CallbackInput { .. }
            | RuntimeEventKind::NativeCollaboration
            | RuntimeEventKind::NativeCompaction(_)
            | RuntimeEventKind::NativeContextSeal(_)
            | RuntimeEventKind::PromptCancelled { .. }
            | RuntimeEventKind::HostTool(_),
        ) => true,
        _ => false,
    }
}

// Apply the same policy before holding settlement evidence and before publication.
pub(super) fn prepare<P: Protocol>(
    facts: &mut Vec<Projection>,
    mut i: usize,
    limit: usize,
    gap: &mut Option<ObservationGap>,
) -> Result<usize> {
    let mut total = 0usize;
    while i < facts.len() {
        if facts.len() > limit {
            return Err(uncertain());
        }
        let p = &mut facts[i];
        let mut bytes = measure::<P>(&p.fact);
        if let Fact::BranchOffered(offer) = &p.fact {
            bytes = bytes.max(size_of::<Projection>().saturating_add(offer.payload_bytes()));
        }
        if bytes > P::MAX_RECEIPT {
            if matches!(
                p.fact.as_evidence(),
                Some(RuntimeEventKind::CapturedTool { .. })
            ) {
                gap.get_or_insert(ObservationGap::Display);
                let Projection { key, fact } = facts.remove(i);
                let Fact::Evidence(event) = fact else {
                    unreachable!()
                };
                let RuntimeEventKind::CapturedTool { record, .. } = *event else {
                    unreachable!()
                };
                facts.insert(
                    i,
                    Projection {
                        key,
                        fact: append(record),
                    },
                );
                continue;
            }
            let optional = optional(&p.fact);
            let reduced = match reduce::<P>(p, gap) {
                Err(_) if optional => Reduced::Skip,
                result => result?,
            };
            match reduced {
                Reduced::Retry => {
                    gap.get_or_insert(ObservationGap::Display);
                    continue;
                }
                Reduced::Skip => {
                    gap.get_or_insert(ObservationGap::Display);
                    facts.remove(i);
                    continue;
                }
                Reduced::Prefix(prefix) => {
                    if facts.len() == limit {
                        gap.get_or_insert(ObservationGap::Display);
                        continue;
                    }
                    facts.insert(i, prefix);
                    continue;
                }
                Reduced::Keep(n) => bytes = n,
            }
        }
        total = total.checked_add(bytes).ok_or_else(uncertain)?;
        i += 1;
    }
    Ok(total)
}

fn measure<P: Protocol>(fact: &Fact) -> usize {
    // Streaming text has no nested containers. Charging a protocol's JSON
    // multiplier here can split one valid native frame into hundreds of events.
    if let Some(RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))) =
        fact.as_evidence()
    {
        if let TimelineFact::AssistantChunk {
            text, reasoning, ..
        } = &record.fact
        {
            return size_of::<Projection>()
                + size_of::<RuntimeEventKind>()
                + record.source_sequences.capacity() * size_of::<u64>()
                + text.capacity()
                + reasoning.capacity();
        }
    }
    P::bytes(fact).max(size_of::<Projection>())
}

enum Reduced {
    Retry,
    Skip,
    Prefix(Projection),
    Keep(usize),
}

fn append(record: TimelineRecord) -> Fact {
    Fact::evidence(RuntimeEventKind::Agent(AgentEvent::Timeline(
        TimelineEvent::Append(record),
    )))
}

fn reduce<P: Protocol>(p: &mut Projection, gap: &mut Option<ObservationGap>) -> Result<Reduced> {
    let Fact::Evidence(event) = &mut p.fact else {
        return Err(uncertain());
    };
    let record = match &mut **event {
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => record,
        RuntimeEventKind::Agent(AgentEvent::Session(
            SessionEvent::ExtensionStatus { .. } | SessionEvent::Title(_),
        )) => return Ok(Reduced::Skip),
        _ => return Err(uncertain()),
    };
    match &mut record.fact {
        TimelineFact::ToolCall(tool) | TimelineFact::SubagentStarted { activity: tool, .. } => {
            omit_preview(tool)
        }
        TimelineFact::ToolResult {
            mutation_diff,
            mutation_hunks,
            output,
            output_truncated,
            ..
        } => {
            if mutation_diff.is_some() || !mutation_hunks.is_empty() {
                *mutation_diff = None;
                *mutation_hunks = Vec::new();
                return Ok(Reduced::Retry);
            }
            omit_output(output, output_truncated);
        }
        TimelineFact::SubagentFinished {
            output,
            output_truncated,
            update,
            ..
        } => {
            *update = None;
            omit_output(output, output_truncated);
        }
        TimelineFact::Custom { .. } | TimelineFact::SessionTitle { .. } => {
            return Ok(Reduced::Skip)
        }
        TimelineFact::AssistantChunk {
            reasoning,
            text,
            turn,
            step,
            usage,
        } => {
            if !reasoning.is_empty() {
                *reasoning = String::new();
                if text.is_empty() && usage.is_none() {
                    return Ok(Reduced::Skip);
                }
                return Ok(Reduced::Retry);
            }
            let mid = text.floor_char_boundary(text.len().div_ceil(2));
            if mid == 0 || mid == text.len() {
                return Err(uncertain());
            }
            let tail = text.split_off(mid);
            let mut prefix = std::mem::replace(text, tail);
            prefix.shrink_to_fit();
            // Only the last piece owns sequence, surface and usage evidence.
            return Ok(Reduced::Prefix(Projection {
                key: p.key,
                fact: append(TimelineRecord {
                    sequence: None,
                    time_ms: record.time_ms,
                    surface: None,
                    source_sequences: vec![],
                    fact: TimelineFact::AssistantChunk {
                        text: prefix,
                        reasoning: String::new(),
                        turn: *turn,
                        step: *step,
                        usage: None,
                    },
                }),
            }));
        }
        TimelineFact::AssistantMessage {
            reasoning,
            text,
            content,
            ..
        } => {
            // A final reply replaces the stream. Charge its retained allocations against
            // the whole batch, never publish multiple finals or duplicate history rows.
            if !reasoning.is_empty()
                || content
                    .iter()
                    .any(|b| matches!(b, ContentBlock::Reasoning(_)))
            {
                gap.get_or_insert(ObservationGap::Display);
            }
            *reasoning = String::new();
            content.retain(|block| !matches!(block, ContentBlock::Reasoning(_)));
            content.shrink_to_fit();
            let bytes = size_of::<Projection>()
                + size_of::<RuntimeEventKind>()
                + record.source_sequences.capacity() * size_of::<u64>()
                + text.capacity()
                + content.capacity() * size_of::<ContentBlock>()
                + content
                    .iter()
                    .map(|block| match block {
                        ContentBlock::Text(s)
                        | ContentBlock::Reasoning(s)
                        | ContentBlock::Image { label: s } => s.capacity(),
                        ContentBlock::Custom { namespace, kind } => {
                            namespace.capacity() + kind.capacity()
                        }
                    })
                    .sum::<usize>();
            return Ok(Reduced::Keep(bytes));
        }
        _ => return Err(uncertain()),
    }
    gap.get_or_insert(ObservationGap::Display);
    let bytes = P::bytes(&p.fact).max(size_of::<Projection>());
    if bytes > P::MAX_RECEIPT {
        return Err(uncertain());
    }
    Ok(Reduced::Keep(bytes))
}

fn omit_output(output: &mut String, truncated: &mut bool) {
    *output = "Output too large for preview".into();
    *truncated = true;
}

fn omit_preview(tool: &mut ToolActivity) {
    tool.preview = None;
    tool.reference = None;
    tool.items = Vec::new();
    tool.summary = "Preview omitted: size limit exceeded".into();
    if let Some(meta) = &mut tool.metadata {
        meta.operand = None;
        meta.command_cwd = None;
        meta.availability = Some(OperandAvailability::Unavailable);
    }
}
