use crate::permissions::handlers::{Acp, AcpCall};
use e_runtime::ToolOperation as Op;
use serde_json::Value;
pub(crate) struct Handler;
pub(crate) enum DshCall<'a> {
    Acp(AcpCall<'a>),
    Bridge(&'a str),
}
impl crate::permissions::handlers::Handler for Handler {
    type Request<'a> = DshCall<'a>;
    fn operation(&self, call: DshCall<'_>) -> Option<Op> {
        match call {
            DshCall::Acp(call) => Acp.operation(call),
            DshCall::Bridge(arguments) => {
                let input: Value = serde_json::from_str(arguments).ok()?;
                input.as_object()?;
                Some(Op::Native)
            }
        }
    }
}
