use e_runtime::ToolOperation as Op;
pub(crate) struct Handler;
pub(crate) enum CodexRequest<'a> {
    Command { line: &'a str, cwd: Option<&'a str> },
    Patch,
    TurnGrant,
}
impl crate::permissions::handlers::Handler for Handler {
    type Request<'a> = CodexRequest<'a>;
    fn operation(&self, request: Self::Request<'_>) -> Option<Op> {
        Some(match request {
            CodexRequest::Command { line, cwd } => Op::Command {
                line: line.into(),
                exact: cwd.is_some_and(|p| std::path::Path::new(p).is_absolute()),
            },
            CodexRequest::Patch => Op::Change,
            CodexRequest::TurnGrant => Op::Grant,
        })
    }
    fn native_turn_policy(&self) -> bool {
        true
    }
}
