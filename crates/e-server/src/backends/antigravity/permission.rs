use crate::permissions::handlers::{Acp, AcpCall};
use e_runtime::ToolOperation;

pub(crate) struct Handler;
impl crate::permissions::handlers::Handler for Handler {
    type Request<'a> = AcpCall<'a>;
    fn native_turn_policy(&self) -> bool {
        true
    }
    fn operation(&self, request: AcpCall<'_>) -> Option<ToolOperation> {
        Acp.operation(request)
    }
}
