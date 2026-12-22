use super::*;

#[derive(Default)]
pub(super) struct Operations {
    barrier: Option<Barrier>,
    shell: Option<(u64, u64, u64)>,
}

pub(super) enum Barrier {
    Route(RouteControl),
    Control(controls::PendingControl),
    Record(records::Execution),
    Mcp(mcp::Operation),
    Cancellation(DshCancellation),
}

pub(super) struct RouteControl {
    pub submission: Option<u64>,
    pub requested: ModelSelection,
    pub operation: OperationId,
    pub fence: Option<OperationId>,
    pub deadline: Option<Instant>,
}

impl Operations {
    pub fn start(&mut self, barrier: Barrier) -> anyhow::Result<()> {
        ensure!(
            self.barrier.is_none(),
            "A native operation is still pending"
        );
        self.barrier = Some(barrier);
        Ok(())
    }

    pub fn busy(&self) -> bool {
        self.barrier.is_some()
    }

    pub fn shell(&self) -> bool {
        self.shell.is_some()
    }

    pub fn acquire_shell(&mut self, client: u64, generation: u64, id: u64) -> anyhow::Result<()> {
        ensure!(self.mcp().is_none(), "Wait for native MCP settlement");
        ensure!(
            self.record().is_none(),
            "Wait for Record restoration before starting local shell work"
        );
        ensure!(!self.shell(), "Local shell is already held");
        self.shell = Some((client, generation, id));
        Ok(())
    }

    pub fn release_shell(&mut self, client: u64, generation: u64, id: u64) {
        if self.shell == Some((client, generation, id)) {
            self.shell = None;
        }
    }

    pub fn controller_changed(&mut self) {
        self.shell = None;
    }

    pub async fn deadline(&self) -> Event {
        let Some((deadline, event)) = self.timeout() else {
            return std::future::pending().await;
        };
        tokio::time::sleep_until(deadline).await;
        event
    }

    fn timeout(&self) -> Option<(Instant, Event)> {
        match self.barrier.as_ref()? {
            Barrier::Route(owner) => Some((owner.deadline?, Event::RouteControlDeadline)),
            Barrier::Control(owner) => Some((owner.deadline?, Event::NativeControlDeadline)),
            Barrier::Record(owner) => Some((owner.deadline?, Event::RecordDeadline)),
            Barrier::Mcp(owner) => Some((owner.deadline, Event::McpDeadline)),
            Barrier::Cancellation(_) => None,
        }
    }

    pub fn cancellation(&self) -> Option<DshCancellation> {
        match &self.barrier {
            Some(Barrier::Cancellation(state)) => Some(*state),
            _ => None,
        }
    }

    pub fn match_cancellation(&mut self) -> anyhow::Result<()> {
        if let Some(Barrier::Cancellation(state)) = &mut self.barrier {
            *state = DshCancellation::Matched;
            return Ok(());
        }
        self.start(Barrier::Cancellation(DshCancellation::Matched))
    }

    pub fn retire_cancellation(&mut self) {
        if self.cancellation().is_some() {
            self.barrier = None;
        }
    }
}

macro_rules! owner {
    ($kind:ident, $ty:ty, $get:ident, $get_mut:ident, $take:ident) => {
        impl Operations {
            pub fn $get(&self) -> Option<&$ty> {
                match &self.barrier {
                    Some(Barrier::$kind(owner)) => Some(owner),
                    _ => None,
                }
            }

            pub fn $get_mut(&mut self) -> Option<&mut $ty> {
                match &mut self.barrier {
                    Some(Barrier::$kind(owner)) => Some(owner),
                    _ => None,
                }
            }

            pub fn $take(&mut self) -> Option<$ty> {
                self.$get()?;
                match self.barrier.take() {
                    Some(Barrier::$kind(owner)) => Some(owner),
                    _ => unreachable!(),
                }
            }
        }
    };
}

owner!(
    Control,
    controls::PendingControl,
    control,
    control_mut,
    take_control
);
owner!(Record, records::Execution, record, record_mut, take_record);
owner!(Mcp, mcp::Operation, mcp, mcp_mut, take_mcp);
owner!(Route, RouteControl, route, route_mut, take_route);
