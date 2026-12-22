use e_agent_acp::permission::{Acp, AcpCall};
use e_runtime::ToolOperation;

pub(crate) struct Handler;
impl e_agent_adapter::permission::Handler for Handler {
    type Request<'a> = AcpCall<'a>;
    fn native_turn_policy(&self) -> bool {
        true
    }
    fn operation(&self, request: AcpCall<'_>) -> Option<ToolOperation> {
        Acp.operation(request)
    }
}
