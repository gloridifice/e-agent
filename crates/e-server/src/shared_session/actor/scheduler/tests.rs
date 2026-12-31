use super::*;

fn row(id: u64, delivery: PromptDelivery) -> Submission {
    Submission {
        id,
        delivery,
        text: id.to_string(),
        route: Route {
            backend: BackendId::Pi,
            model: None,
        },
        record: None,
        phase: SubmissionPhase::Queued,
        agent_transition: false,
        display: None,
    }
}

#[test]
fn rejected_recovery_send_restores_the_original_barrier_and_selection() -> anyhow::Result<()> {
    use PromptDelivery::*;
    for uncertain in [false, true] {
        let mut q = Scheduler::default();
        let first = q.insert(row(1, AfterTurn), false)?;
        q.commit(first);
        q.fail("lost", uncertain);
        q.await_user();
        let before = q.project(None);
        let attempt = q.insert(row(2, Asap), true)?;
        q.rollback(attempt);
        assert_eq!(q.project(None), before);
        assert_eq!(q.cancellation(1).is_err(), uncertain);
        let retry = q.insert(row(2, AfterTurn), true)?;
        q.commit(retry);
        q.remember_controller_send(2);
        let later = q.insert(row(3, Asap), false)?;
        q.commit(later);
        q.remember_controller_send(3);
        assert_eq!(q.head().unwrap().id, 2);
        q.remove_waiting(2, "2")?;
        assert!(!q.waiting_for_send());
        assert_eq!(q.head().unwrap().id, 3);
        q.remove_waiting(3, "3")?;
        assert!(q.waiting_for_send());
    }
    Ok(())
}
