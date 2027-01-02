use e_runtime::{
    agent::{TimelineEvent, TimelineFact, TimelineRecord},
    shared_session::Update,
    AgentEvent,
};
use std::time::Duration;
use tokio::time::Instant;

const WINDOW: Duration = Duration::from_millis(16);
const LIMIT: usize = 8 * 1024;

#[derive(Default)]
pub(super) struct Buffer(Option<Box<Pending>>);

struct Pending {
    record: TimelineRecord,
    deadline: Instant,
}

pub(super) fn update(record: TimelineRecord) -> Update {
    Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record)))
}

// Only plain deltas can share a subscription sequence and replay entry.
pub(super) fn eligible(record: &TimelineRecord) -> bool {
    record.sequence.is_none()
        && record.surface.is_none()
        && record.source_sequences.is_empty()
        && matches!(&record.fact,
            TimelineFact::AssistantChunk { text, reasoning, usage: None, .. }
            if text.is_empty() != reasoning.is_empty() && text.len() + reasoning.len() < LIMIT)
}

impl Buffer {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.0.as_ref().map(|pending| pending.deadline)
    }

    pub(super) fn start(&mut self, record: TimelineRecord) {
        debug_assert!(self.0.is_none());
        self.0 = Some(Box::new(Pending {
            record,
            deadline: Instant::now() + WINDOW,
        }));
    }

    pub(super) fn append(&mut self, next: &TimelineRecord) -> bool {
        let Some(pending) = self.0.as_mut() else {
            return false;
        };
        if !eligible(next)
            || pending.record.time_ms != next.time_ms
            || Instant::now() >= pending.deadline
        {
            return false;
        }
        use TimelineFact::AssistantChunk;
        let (
            AssistantChunk {
                text,
                reasoning,
                turn,
                step,
                ..
            },
            AssistantChunk {
                text: more,
                reasoning: thought,
                turn: t,
                step: s,
                ..
            },
        ) = (&mut pending.record.fact, &next.fact)
        else {
            return false;
        };
        if turn != t
            || step != s
            || text.is_empty() != more.is_empty()
            || text.len() + reasoning.len() + more.len() + thought.len() > LIMIT
        {
            return false;
        }
        text.push_str(more);
        reasoning.push_str(thought);
        true
    }

    pub(super) fn full(&self) -> bool {
        self.0.as_ref().is_some_and(|p| matches!(&p.record.fact,
            TimelineFact::AssistantChunk { text, reasoning, .. } if text.len() + reasoning.len() == LIMIT))
    }

    pub(super) fn take(&mut self) -> Option<TimelineRecord> {
        self.0.take().map(|p| p.record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_session::{activation, actor::Actor, BranchLaunch, SUBSCRIPTION_QUEUE};
    use crate::storage::{ConversationId, Store};
    use e_runtime::{shared_session::ServerMessage, BackendId};
    use std::sync::{Arc, Weak};
    use tokio::sync::mpsc;

    fn delta(text: &str, reasoning: &str) -> TimelineRecord {
        TimelineRecord {
            sequence: None,
            time_ms: None,
            source_sequences: vec![],
            surface: None,
            fact: TimelineFact::AssistantChunk {
                text: text.into(),
                reasoning: reasoning.into(),
                turn: Some(1),
                step: Some(2),
                usage: None,
            },
        }
    }

    #[tokio::test(start_paused = true)]
    async fn window_is_fixed_and_metadata_is_never_swallowed() {
        let mut buffer = Buffer::default();
        buffer.start(delta("A", ""));
        let deadline = buffer.deadline().unwrap();
        tokio::time::advance(Duration::from_millis(15)).await;
        assert!(buffer.append(&delta(" B", "")));
        assert_eq!(buffer.deadline(), Some(deadline));
        let mut next = delta("C", "");
        next.sequence = Some(7);
        assert!(!buffer.append(&next));
        next.sequence = None;
        let TimelineFact::AssistantChunk { step, .. } = &mut next.fact else {
            unreachable!()
        };
        *step = Some(3);
        assert!(!buffer.append(&next));
        assert!(!buffer.append(&delta("", "thought")));
        assert!(!buffer.append(&delta("text", "mixed")));
        assert!(!buffer.append(&delta(&"字".repeat(LIMIT / 3), "")));
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(!buffer.append(&delta("C", "")));
        assert_eq!(buffer.take(), Some(delta("A B", "")));
    }

    async fn actor(temp: &tempfile::TempDir) -> anyhow::Result<Actor> {
        let cwd = temp.path().join("work");
        std::fs::create_dir(&cwd)?;
        Actor::open(
            Store::open(Some(temp.path().join("state"))).await?,
            ConversationId::random()?,
            1,
            Some(activation::New {
                backend: BackendId::Omp,
                cwd: Some(cwd),
                executable: None,
                route: None,
                project_approval: None,
            }),
            BranchLaunch::default(),
            Weak::new(),
        )
        .await
    }

    #[tokio::test]
    async fn stalled_subscriber_is_logged_only_when_capacity_is_exceeded() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let mut actor = actor(&temp).await?;
        let service = crate::shared_session::Service::new(actor.store.clone());
        actor.registry = Arc::downgrade(&service.0);
        let (tx, rx) = mpsc::channel(SUBSCRIPTION_QUEUE);
        actor.subscriptions.prepare(1, None, None, false)?;
        actor.subscriptions.register(1, None, None, tx, None);
        for n in 0..64 {
            actor.broadcast(Update::WorktreeCount(n))?;
        }
        assert_eq!(rx.len(), 64);
        assert!(actor.subscriptions.owner().is_some());
        actor.broadcast(Update::WorktreeCount(64))?;
        assert!(actor.subscriptions.owner().is_none());
        let log = temp.path().join("state/logs/native-dispatch.log");
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if std::fs::read_to_string(&log).is_ok_and(|s| {
                    s.contains(
                    "backend=omp stage=subscription reason=queue_full capacity=64 dropped_peers=1"
                )
                }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        Ok(())
    }

    #[tokio::test]
    async fn burst_preserves_control_boundaries_and_replay() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let mut actor = actor(&temp).await?;
        let (tx, mut rx) = mpsc::channel(SUBSCRIPTION_QUEUE);
        let join = actor.subscriptions.prepare(1, None, None, false)?;
        actor.subscriptions.register(1, None, None, tx, None);
        let owner = actor.subscriptions.owner();
        tokio::time::pause();
        for _ in 0..(8 * LIMIT) {
            actor.broadcast(update(delta("", "x")))?;
        }
        assert_eq!(rx.len(), 8);
        actor.broadcast(update(delta("", "思考")))?;
        actor.broadcast(update(delta("答", "")))?;
        actor.broadcast(update(delta(" 案", "")))?;
        actor.broadcast(Update::WorktreeCount(3))?;
        assert_eq!(actor.subscriptions.owner(), owner);
        assert_eq!(rx.len(), 11);
        let mut replay = vec![];
        actor
            .subscriptions
            .replay(1, join.replay_through, None, &[], &mut replay);
        assert_eq!(replay.len(), 11);
        for (i, expected) in replay.iter().enumerate() {
            let live = rx.try_recv()?;
            assert!(Arc::ptr_eq(&live, expected));
            let ServerMessage::Update { sequence, update } = live.as_ref() else {
                panic!()
            };
            assert_eq!(*sequence, join.replay_through + i as u64 + 1);
            if i == 10 {
                assert!(matches!(update, Update::WorktreeCount(3)));
            } else {
                let Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) = update
                else {
                    panic!()
                };
                assert_eq!(
                    record,
                    &match i {
                        8 => delta("", "思考"),
                        9 => delta("答 案", ""),
                        _ => delta("", &"x".repeat(LIMIT)),
                    }
                );
            }
        }
        Ok(())
    }
}
