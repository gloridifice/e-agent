use super::{field, id, session_agents, text, Field, Operation, Tool};
use serde_json::json;

fn operation(name: &'static str, usage: &'static str, fields: Vec<Field>) -> Operation {
    Operation {
        name,
        usage,
        fields,
    }
}

fn label(name: &'static str, description: &'static str) -> Field {
    field(
        name,
        json!({"type":"string","minLength":1,"maxLength":128}),
        description,
    )
}

pub(super) fn spec() -> Tool {
    let agent = field("agent", session_agents(), "Enabled target agent.");
    let provider = text("provider", "Provider from the enabled route.");
    let model = text("model", "Model ID from that route, separate from provider.");
    let effort = text("reasoning_effort", "Concrete effort ID, never a policy name. Required for fixed (copy the route's effort) and bot_decides (choose from supported_reasoning_efforts). Omit for native_default or when inheriting the entire route.");
    let prompt = text(
        "prompt",
        "New self-contained ordinary brief, not a slash command.",
    )
    .required();
    let confirmation = field("user_confirmed", json!({"type":"boolean"}), "Set true only with explicit consent for this target and action on a local user turn, never a callback.").required();
    let conversation = id("conversation", "Exact project conversation ID.");
    let assigned = id(
        "task_id",
        "Latest assignment ID if assigned. Omit for an unassigned session.",
    );
    let dispatch = id(
        "dispatch_id",
        "Current dispatch ID from status after queued promotion; otherwise omit.",
    );
    let task = id("task_id", "Latest assignment ID from status.");
    let fact = id("fact_id", "Saved fact ID returned by recall.").required();
    let memory = text("text", "Project fact to store.").required();
    let operations = vec![
        operation("launch", "Start a new assignment using a complete enabled route.", vec![
            agent.clone().required(), provider.clone().required(), model.clone().required(), effort.clone(),
            text("title", "Display title for the new conversation.").required(), prompt.clone(),
            text("workspace", "Existing project checkout. Defaults to the current checkout."),
            label("work", "Stable work label, up to 128 UTF-8 bytes. Omit for unlabelled work."),
            label("role", "Duty within work, up to 128 UTF-8 bytes. Omit for no role or without work."),
        ]),
        operation("status", "No filter returns enabled routes, recent tasks and management handles. Choose at most one filter: task_id, conversation or work with optional role.", vec![
            id("task_id", "One assignment's outcome, including older assignments. Any prior_success is an earlier dispatch, not the final result. Omit for other filters."),
            id("conversation", "Exact project conversation ID for its latest assignment or management handle. Omit for other filters."),
            label("work", "Exact work label for current owners (up to 32, newest first). Omit for other filters."),
            label("role", "Exact role within work. Omit to include all roles."),
        ]),
        operation("takeover", "Transfer control without sending a prompt or stopping work.", vec![
            conversation.clone().required(), confirmation.clone(), assigned.clone(),
            id("dispatch_id", "Current dispatch ID for running work. Otherwise omit."),
        ]),
        operation("recover", "Prepare an uncertain assignment or failed binding for a new brief; do not replay the old input.", vec![
            conversation.required(), confirmation, assigned,
        ]),
        operation("follow_up", "Continue the same conversation. Supply exactly one of task_id or management_id. Inherit work and role; omit both. Omit the entire route to inherit an authorized selection, or supply agent, provider and model together at idle. A complete route without effort selects native_default even for the same model. Running work accepts one queued same-route brief.", vec![
            prompt, task.clone(),
            id("management_id", "Temporary handle instead of task_id for the first separately authorized brief after takeover or recovery. Only on an ordinary user turn. Omit dispatch_id."),
            dispatch.clone(), agent, provider, model, effort,
        ]),
        operation("stop", "Interrupt your admitted assignment.", vec![task.required(), dispatch]),
        operation("remember", "Save an explicit project fact.", vec![memory.clone(),
            field("pinned", json!({"type":"boolean"}), "Pin this fact. Default false.")]),
        operation("update", "Replace an existing project fact.", vec![fact.clone(), memory,
            field("pinned", json!({"type":"boolean"}), "New pin state.").required()]),
        operation("forget", "Remove a project fact.", vec![fact]),
        operation("recall", "Find project facts.", vec![text("query", "Text to search for.").required()]),
    ];
    let names: Vec<_> = operations.iter().map(|op| op.name).collect();
    let mut fields = vec![field(
        "operation",
        json!({"type":"string","enum":names}),
        "Select one operation. Supply only its fields and omit unused values, never null.",
    )
    .required()];
    // Keep a flat declaration for native clients. Requiredness beyond the selector depends on the operation.
    for param in operations.iter().flat_map(|op| &op.fields) {
        if let Some(existing) = fields.iter().find(|f| f.name == param.name) {
            debug_assert_eq!(existing.schema, param.schema);
        } else {
            fields.push(Field {
                required: false,
                ..param.clone()
            });
        }
    }
    Tool {
        name: "e_bot",
        summary: "Manage project assignments, sessions and memory.",
        fields,
        operations,
    }
}
