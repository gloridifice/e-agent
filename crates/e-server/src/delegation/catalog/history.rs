use super::{field, id, object, text, tool, Field, Tool};
use serde_json::json;

fn limit() -> Field {
    field(
        "limit",
        json!({"type":"integer","minimum":1,"maximum":32}),
        "Page size. Default 20.",
    )
}

fn search() -> Vec<Field> {
    let sequence = json!({"type":"integer","minimum":0});
    vec![
        text("keyword", "Substring in record text. Omit to match any text."),
        field("kind", json!({"type":"string","enum":["user","assistant","tool_summary"]}), "Record type. Omit for all kinds."),
        text("tool", "Exact tool name. Omit for any tool."),
        text("status", "Tool outcome such as completed or failed. Omit for any outcome."),
        text("agent", "Recorded agent name. Omit for any agent."),
        field("operation", json!({"type":"string","enum":["read","write","edit","command","search","list","custom"]}), "Tool operation filter. Omit for any operation."),
        text("shell", "Lowercase shell name such as bash, pwsh or unknown. Omit for any shell."),
        field("before", sequence.clone(), "Exclusive upper sequence. Omit for no extra upper bound."),
        field("after", sequence.clone(), "Exclusive lower sequence. Default 0."),
        field("through", sequence, "Inclusive snapshot watermark. Omit initially for the latest; reuse next bounds with unchanged filters and order."),
        field("order", json!({"type":"string","enum":["asc","desc"]}), "Sequence order. Default desc (newest first)."),
        limit(),
    ]
}

fn read() -> Vec<Field> {
    vec![
        id("id", "Record ID returned by history search, not a conversation ID.").required(),
        field("field", json!({"type":"string","enum":["message","arguments","result","all"]}), "Default message. For raw tool data request arguments or result separately; all does not release raw fields."),
        field("offset", json!({"type":"integer","minimum":0}), "UTF-8 byte offset. Start at 0 (default), then use the exact next_offset until absent or null."),
        field("bytes", json!({"type":"integer","minimum":4,"maximum":8192}), "Maximum page bytes. Default 8192."),
        id("grant", "Omit initially. Raw fields require controller approval except in Full access. Continue with the returned grant for the same conversation, record and field."),
    ]
}

pub(super) fn tools(bot: bool) -> [Tool; 9] {
    let conversation = id(
        "conversation_id",
        "Exact other conversation ID from e_session_list.",
    )
    .required();
    let cursor = object(
        "before",
        vec![
            field(
                "activity_unix_ms",
                json!({"type":"integer"}),
                "Activity timestamp from the returned cursor.",
            )
            .required(),
            id("id", "Conversation ID from the returned cursor.").required(),
        ],
        "Omit on the first page, then copy the returned next cursor without changing filters.",
    );
    let mut list = vec![
        text("workspace", "Exact workspace directory. Defaults to the current directory."),
        field("name", json!({"type":"string","minLength":1,"maxLength":512}), "Display title, exact before substring (up to 512 UTF-8 bytes). Omit for all titles."),
        field("latest", json!({"type":"boolean"}), "Only the most recent by activity, including ties. Default false. Omit when filtering by name."),
        limit(), cursor,
    ];
    if !bot {
        list.push(field(
            "all_workspaces",
            json!({"type":"boolean"}),
            "Search across workspaces. Default false. Omit workspace if true.",
        ));
    }
    [
        tool("e_history_search", "Find record IDs in this conversation, not bodies.", search()),
        tool("e_history_read", "Read a page of a record in this conversation.", read()),
        tool("e_session_list", "Find other saved conversations by workspace or title.", list),
        tool("e_session_status", "Inspect another conversation's live progress.", vec![conversation.clone()]),
        tool("e_session_search", "Find record IDs in another conversation.", vec![conversation.clone(),
            object("search", search(), "History filters. Use {} for defaults; put next bounds inside search.").required()]),
        tool("e_session_read", "Read a record in another conversation.", vec![conversation.clone(),
            object("read", read(), "History page request for this conversation.").required()]),
        tool("e_session_watch", "Wait once for another conversation's current work.", vec![conversation,
            field("purpose", json!({"type":"string","minLength":1,"maxLength":512}), "Reason for waiting, at most 512 UTF-8 bytes. Only watching registers a callback; already_idle and unavailable do not.").required()]),
        tool("e_session_unwatch", "Cancel your watch, not the target's work.", vec![id("watch_id", "Watch ID returned by e_session_watch or e_session_watches.").required()]),
        tool("e_session_watches", "List your pending and recent watches.", vec![]),
    ]
}
