use e_runtime::ToolOperation as Op;
pub(crate) struct Handler;
impl crate::permissions::handlers::Handler for Handler {
    type Request<'a> = &'a str;
    fn operation(&self, tool: &str) -> Option<Op> {
        match tool {
            "Edit" | "Write" => Some(Op::Change),
            "Read" | "Grep" | "Glob" => Some(Op::Read),
            _ => None,
        }
    }
}
