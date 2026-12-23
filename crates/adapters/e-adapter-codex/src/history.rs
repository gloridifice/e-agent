use e_runtime::{
    agent::{TimelineFact, TimelineRecord},
    BackendId, HistoryContent, HistoryExport, HistoryExportRequest, HistoryItem, HistoryOmission,
    RuntimeError, RuntimeErrorKind,
};
use serde_json::{json, Value};

use super::{
    protocol::{self, Page, Turn, TurnStatus},
    wire::{decode_value, fault, Exchange, Wire},
};

const MAX_HISTORY_BYTES: usize = 512 * 1024;
const MAX_PAGES: usize = 4;
const PAGE_LIMIT: usize = 8;

/// Finalized projection of the current native branch; not a continuation or a handoff.
pub(crate) async fn snapshot(
    wire: &mut Wire,
    thread: &str,
) -> Result<(Vec<TimelineRecord>, bool), RuntimeError> {
    let mut cursor = None;
    let mut seen_cursors = std::collections::HashSet::new();
    let mut seen_turns = std::collections::HashSet::new();
    let mut turns = Vec::new();
    let mut bytes = 0;
    let mut incomplete = false;
    'pages: for _ in 0..MAX_PAGES {
        let page: Page<Turn> = decode_value(wire.exchange("thread/turns/list", json!({
            "threadId":thread, "cursor":cursor, "limit":PAGE_LIMIT, "sortDirection":"desc", "itemsView":"full"
        })).await?)?;
        if page.data.len() > PAGE_LIMIT {
            return Err(fault("Codex history exceeded the requested page limit"));
        }
        cursor = page.next_cursor;
        for mut turn in page.data {
            if !seen_turns.insert(turn.id.clone()) {
                return Err(fault("Codex history repeated a native turn"));
            }
            if turn.status == TurnStatus::InProgress
                || turn
                    .items_view
                    .as_deref()
                    .is_some_and(|view| view != "full")
            {
                incomplete = true;
                continue;
            }
            turn.items
                .iter_mut()
                .for_each(protocol::discard_image_result);
            let size = serde_json::to_vec(&turn.items)
                .map_err(|_| fault("Invalid Codex history items"))?
                .len();
            if bytes + size > MAX_HISTORY_BYTES {
                incomplete = true;
                break 'pages;
            }
            bytes += size;
            turns.push(turn);
        }
        let Some(next) = &cursor else { break };
        if !seen_cursors.insert(next.clone()) {
            return Err(fault("Codex history repeated its pagination cursor"));
        }
    }
    let mut facts = Vec::new();
    for turn in turns.into_iter().rev() {
        facts.push(TimelineFact::TurnStart);
        for item in turn.items {
            if let Some(fact) = protocol::item_fact(&item, None, facts.len() as u64) {
                facts.push(fact);
            } else if let Some(id) = item.get("id").and_then(serde_json::Value::as_str) {
                let scoped_id = format!("{}:{id}", turn.id);
                if let Some(mut result) = protocol::tool_result(&item, scoped_id.clone(), "", false)
                {
                    // Keep the typed display operands, not historical output.
                    if let TimelineFact::ToolResult {
                        output,
                        output_truncated,
                        ..
                    } = &mut result
                    {
                        *output_truncated |= !output.is_empty();
                        output.clear();
                    }
                    if let Some(call) = protocol::tool_call(&item, scoped_id, None) {
                        facts.extend([call.fact(), result]);
                    }
                }
            }
        }
        facts.push(TimelineFact::TurnEnd {
            reason: Some(turn.status.label().into()),
            error_message: None,
            error_code: None,
        });
    }
    Ok((
        facts.into_iter().map(record).collect(),
        incomplete || cursor.is_some(),
    ))
}

pub(crate) async fn export(
    wire: &mut impl Exchange,
    thread: &str,
    request: HistoryExportRequest,
) -> Result<HistoryExport, RuntimeError> {
    let mut turns = request.max_turns.min(MAX_PAGES * PAGE_LIMIT);
    let item_limit = request.max_items.min(512);
    let byte_limit = request.max_text_bytes.min(MAX_HISTORY_BYTES);
    if turns == 0 || item_limit == 0 || byte_limit == 0 {
        return Err(RuntimeError::new(
            RuntimeErrorKind::Rejected,
            "History export limits must be nonzero",
        ));
    }
    let mut export = HistoryExport {
        backend: BackendId::Codex,
        source_id: thread.into(),
        head_turn: None,
        items: Vec::new(),
        omissions: Vec::new(),
    };
    let mut cursor = None;
    let mut seen_cursors = std::collections::HashSet::new();
    let mut seen_turns = std::collections::HashSet::new();
    let mut bytes = 0;
    let mut items_seen = 0;
    'pages: for _ in 0..MAX_PAGES {
        if turns == 0 {
            break;
        }
        let limit = PAGE_LIMIT.min(turns);
        let page: Page<Turn> = decode_value(wire.exchange("thread/turns/list", json!({
            "threadId":thread,"cursor":cursor,"limit":limit,"sortDirection":"desc","itemsView":"full"
        })).await?)?;
        if page.data.len() > limit || (page.data.is_empty() && page.next_cursor.is_some()) {
            return Err(fault("Invalid Codex history page"));
        }
        turns -= page.data.len();
        cursor = page.next_cursor;
        for turn in page.data {
            if !protocol::valid_id(&turn.id) || !seen_turns.insert(turn.id.clone()) {
                return Err(fault("Invalid or repeated Codex history turn ID"));
            }
            export.head_turn.get_or_insert_with(|| turn.id.clone());
            if turn.status == TurnStatus::InProgress
                || turn
                    .items_view
                    .as_deref()
                    .is_some_and(|view| view != "full")
            {
                omit(&mut export, HistoryOmission::UnfinishedOrPartialTurn);
                continue;
            }
            let mut seen_items = std::collections::HashSet::new();
            for item in turn.items.into_iter().rev() {
                if items_seen == item_limit {
                    omit(&mut export, HistoryOmission::Limit);
                    break 'pages;
                }
                items_seen += 1;
                let Some(content) = history_content(&item) else {
                    omit(&mut export, HistoryOmission::NonTextOrPrivateItem);
                    continue;
                };
                let item_id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| protocol::valid_id(id) && seen_items.insert((*id).to_owned()))
                    .ok_or_else(|| fault("Invalid or repeated Codex history item ID"))?;
                let (assistant, text) = content;
                if bytes + text.len() > byte_limit {
                    omit(&mut export, HistoryOmission::Limit);
                    break 'pages;
                }
                bytes += text.len();
                export.items.push(HistoryItem {
                    turn_id: turn.id.clone(),
                    item_id: item_id.into(),
                    content: if assistant {
                        HistoryContent::Assistant(text)
                    } else {
                        HistoryContent::User(text)
                    },
                });
            }
        }
        let Some(next) = &cursor else { break };
        if !protocol::valid_id(next) || !seen_cursors.insert(next.clone()) {
            return Err(fault("Invalid or repeated Codex history cursor"));
        }
    }
    if cursor.is_some() {
        omit(&mut export, HistoryOmission::Limit);
    }
    export.items.reverse();
    Ok(export)
}

fn omit(export: &mut HistoryExport, omission: HistoryOmission) {
    if !export.omissions.contains(&omission) {
        export.omissions.push(omission);
    }
}

fn history_content(item: &Value) -> Option<(bool, String)> {
    match item.get("type")?.as_str()? {
        "agentMessage" => Some((true, item.get("text")?.as_str()?.into())),
        "userMessage" => {
            let blocks = item.get("content")?.as_array()?;
            let text = blocks
                .iter()
                .map(|block| {
                    (block.get("type")?.as_str()? == "text").then_some(block.get("text")?.as_str()?)
                })
                .collect::<Option<Vec<_>>>()?;
            Some((false, text.join("\n")))
        }
        _ => None,
    }
}

pub(crate) fn record(fact: TimelineFact) -> TimelineRecord {
    TimelineRecord {
        sequence: None,
        time_ms: None,
        surface: None,
        source_sequences: Vec::new(),
        fact,
    }
}
