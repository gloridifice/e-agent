use super::*;

pub(crate) struct ReturnContext {
    pub text: String,
    pub rows: Vec<TaskReturn>,
    pub through: i64,
    pub watches: bool,
    pub has_watch: bool,
}

impl ReturnContext {
    pub(crate) const TOO_LARGE: &'static str = "Message and pending results exceed destination capacity. Shorten the message or inspect and discard queued returns.";

    pub(crate) fn provider_text(&self, instruction: &str) -> String {
        format!("{instruction}{}", self.text)
    }
}

impl LiveTranscript {
    pub(crate) async fn prepare_return_input(
        &mut self,
        op: OperationId,
        request: &mut AgentRequest,
        (bundle, destination): (ReturnContext, storage::ReturnDestination),
        catalog: &e_runtime::agent::CatalogEvent,
        memory: Option<&str>,
    ) -> storage::Result<()> {
        if !self.switch_ready()
            || !matches!(request, AgentRequest::Input { .. })
            || (!self.tracks_native_admission() && self.backend != BackendId::Pi)
        {
            return Err(storage::Error::Conflict(
                "A confirmed ordinary input is required to deliver pending results",
            ));
        }
        self.prepare_native_input(
            op,
            request,
            Vec::new(),
            Purpose::Recovery(bundle, destination, catalog, memory),
        )
        .await
        .map(drop)
        .map_err(|error| match error {
            storage::Error::ContextModelBudget | storage::Error::ContextTransportCapacity => {
                storage::Error::Limit(ReturnContext::TOO_LARGE)
            }
            error => error,
        })
    }

    pub(crate) fn take_input_returns(&mut self) -> Vec<TaskReturn> {
        self.native_input
            .as_mut()
            .filter(|i| i.state == DeliveryState::Accepted)
            .and_then(|i| i.returns.as_mut())
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub(crate) fn return_echo(&self, event: &AgentEvent) -> bool {
        let Some(input) = self.native_input.as_ref().filter(|i| i.returns.is_some()) else {
            return false;
        };
        matches!(event,AgentEvent::Timeline(TimelineEvent::Append(record)) if matches!(&record.fact,TimelineFact::UserMessage{text,..} if text==&input.wire_text))
    }

    pub(super) fn discard_unadmitted(&mut self) -> Option<String> {
        let input = self.native_input.take()?;
        if let Some(rows) = input.returns {
            self.discarded_returns.extend(
                rows.iter()
                    .filter_map(|row| storage::TaskId::parse(&row.task).ok()),
            );
        }
        Some(input.text)
    }

    pub(crate) fn take_discarded_returns(&mut self) -> Vec<storage::TaskId> {
        std::mem::take(&mut self.discarded_returns)
    }

    pub(crate) fn take_unwritten_return(
        &mut self,
        operation: OperationId,
        callback: bool,
    ) -> storage::Result<Option<ReturnWithdrawal>> {
        let Some(input) = self.native_input.as_ref().filter(|i| {
            i.op == operation
                && i.state == DeliveryState::Uncertain
                && (i.returns.is_some() || (callback && i.context_excluded && i.context.is_none()))
        }) else {
            return Ok(None);
        };
        if !input.buffered.is_empty() {
            return Err(storage::Error::Conflict(
                "Conflicting native input evidence",
            ));
        }
        let input = self.native_input.take().expect("matched input");
        Ok(Some(if input.returns.is_some() {
            ReturnWithdrawal::Bundle(input.delivery, input.context)
        } else {
            ReturnWithdrawal::Idle(input.delivery)
        }))
    }
}

pub(crate) enum ReturnWithdrawal {
    Bundle(storage::OperationId, Option<storage::OperationId>),
    Idle(storage::OperationId),
}

impl ReturnWithdrawal {
    pub(crate) async fn commit(
        &self,
        lease: &Conversation,
    ) -> storage::Result<Vec<storage::TaskId>> {
        match self {
            Self::Bundle(input, context) => {
                lease
                    .withdraw_return_input(input.clone(), context.clone())
                    .await
            }
            Self::Idle(input) => {
                // The local send fence itself may have failed before handoff.
                let state = lease.delivery(input.clone()).await?.map(|row| row.state);
                match state {
                    Some(from @ (DeliveryState::Prepared | DeliveryState::Uncertain)) => {
                        lease
                            .transition_delivery(input.clone(), from, DeliveryState::Rejected)
                            .await?;
                    }
                    Some(DeliveryState::Rejected) => (),
                    _ => return Err(storage::Error::Conflict("Conflicting callback input fence")),
                }
                Ok(Vec::new())
            }
        }
    }
}
