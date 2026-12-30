use super::*;

pub(super) enum DeltaKind {
    Text,
    Reasoning,
    Output,
    Progress,
}

pub(super) enum Notice {
    Turn(Turn),
    Item {
        native: String,
        item: Value,
        completed: bool,
    },
    Delta(DeltaKind, Delta),
    Retry {
        native: String,
        params: Value,
    },
}

impl Notice {
    pub(super) fn native(&self) -> &str {
        match self {
            Self::Turn(turn) => &turn.id,
            Self::Delta(_, delta) => &delta.turn_id,
            Self::Item { native, .. } | Self::Retry { native, .. } => native,
        }
    }
}

// Decode before any linked operation can observe a turn, its items or a decision.
pub(super) fn decode(
    method: &str,
    mut params: Value,
    thread: &str,
) -> Result<Option<Incoming<Codex>>> {
    let invalid = || fault("Invalid Codex notification");
    let native = |params: &Value| {
        params["turnId"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(invalid)
    };
    let notice = match method {
        // A resolution can also retire a negative reply sent for another thread.
        "serverRequest/resolved" => {
            return Ok(Some(Incoming::Notification(
                vec![Selector::Turn],
                Message::Resolved(decode_value(params)?),
            )))
        }
        _ if params["threadId"] != thread => return Ok(None),
        "thread/closed" => {
            return Ok(Some(Incoming::Notification(
                vec![Selector::Closed],
                Message::Closed,
            )))
        }
        "thread/settings/updated" => {
            let model = controls::settings_update(&params["threadSettings"]).ok_or_else(invalid)?;
            return Ok(Some(Incoming::Notification(
                vec![Selector::Settings],
                Message::Settings(model),
            )));
        }
        "turn/started" | "turn/completed" => {
            let TurnReply { mut turn } = decode_value(params)?;
            if (method == "turn/started") != (turn.status == TurnStatus::InProgress) {
                return Err(invalid());
            }
            for item in &mut turn.items {
                protocol::discard_image_result(item);
            }
            Notice::Turn(turn)
        }
        "item/started" | "item/completed" => {
            let native = native(&params)?;
            let mut item = params
                .get_mut("item")
                .filter(|i| i.is_object())
                .ok_or_else(invalid)?
                .take();
            protocol::discard_image_result(&mut item);
            Notice::Item {
                native,
                item,
                completed: method == "item/completed",
            }
        }
        "error" => Notice::Retry {
            native: native(&params)?,
            params,
        },
        _ => {
            let kind = match method {
                "item/agentMessage/delta" => DeltaKind::Text,
                "item/reasoning/summaryTextDelta" => DeltaKind::Reasoning,
                "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
                    DeltaKind::Output
                }
                "item/reasoning/textDelta" | "item/plan/delta" => DeltaKind::Progress,
                _ => return Ok(None),
            };
            let delta: Delta = decode_value(params)?;
            if !protocol::valid_id(&delta.item_id) {
                return Err(invalid());
            }
            Notice::Delta(kind, delta)
        }
    };
    if !protocol::valid_id(notice.native()) {
        return Err(invalid());
    }
    Ok(Some(Incoming::Notification(
        vec![Selector::Turn],
        Message::Notice(notice),
    )))
}
