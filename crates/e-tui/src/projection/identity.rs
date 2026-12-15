use e_runtime::{
    transcript_key::{RowKey, Scope},
    Binding,
};

use crate::display::DisplayId;

#[derive(Debug)]
pub(crate) struct Identity {
    pub scope: Scope,
    partials: [Option<Partial>; 2],
}

#[derive(Debug)]
struct Partial {
    turn: Option<u64>,
    step: Option<u64>,
    id: DisplayId,
}

impl Identity {
    pub fn new(conversation: &str, stream: &str, binding: Option<Binding>) -> Self {
        Self {
            scope: Scope::new(conversation, stream, binding),
            partials: [None, None],
        }
    }

    pub fn settle(&mut self) {
        self.partials = [None, None];
    }

    pub fn assistant(
        &mut self,
        turn: Option<u64>,
        step: Option<u64>,
        reasoning: bool,
        streaming: bool,
    ) -> DisplayId {
        let kind = if reasoning {
            "thinking"
        } else {
            "assistant-answer"
        };
        if let Some(key) = self.scope.assistant(turn, step, reasoning) {
            return display(kind, key);
        }
        let slot = &mut self.partials[usize::from(reasoning)];
        let id = slot
            .take()
            .filter(|partial| (partial.turn, partial.step) == (turn, step))
            .map(|partial| partial.id)
            .unwrap_or_else(|| display(kind, self.scope.local()));
        if streaming {
            *slot = Some(Partial {
                turn,
                step,
                id: id.clone(),
            });
        }
        id
    }
}

pub(crate) fn display(kind: &str, key: RowKey) -> DisplayId {
    let source = match key {
        RowKey::History {
            conversation,
            sequence,
        } => format!("history:{conversation}:{sequence}"),
        RowKey::Submission { stream, id } => {
            format!("submission:{}:{}:{id}", stream.conversation, stream.stream)
        }
        RowKey::Activity {
            stream,
            binding,
            id,
        } => format!(
            "activity:{}:{}:{}:{}:{}:{id}",
            stream.conversation,
            stream.stream.len(),
            stream.stream,
            binding.instance,
            binding.epoch
        ),
        RowKey::Assistant {
            stream,
            binding,
            turn,
            step,
            reasoning,
        } => format!(
            "assistant:{}:{}:{}:{}:{turn}:{step}:{reasoning}",
            stream.conversation, stream.stream, binding.instance, binding.epoch
        ),
        RowKey::Local { view, ordinal } => format!("local:{view}:{ordinal}"),
    };
    DisplayId::correlated(kind, &source)
}

pub(crate) fn activity(identity: Option<&Identity>, id: &str) -> DisplayId {
    identity
        .and_then(|identity| identity.scope.activity(id))
        .map_or_else(
            || DisplayId::correlated("tool-call", id),
            |key| display("tool-call", key),
        )
}
