//! Display-only projection for Pi extension content without a dedicated surface.

use std::collections::HashMap;

use e_runtime::agent::TimelineFact;
use serde_json::Value;

use crate::protocol::{
    expects_extension_reply, RpcRecord, MCP_SIGN_IN_INPUT, MCP_SIGN_IN_NOTICE, TASK_RESULT_TYPE,
};

const MAX_TEXT: usize = 2048;
const MAX_TITLE: usize = 256;
const MAX_PARTS: usize = 32;
const MAX_WIDGETS: usize = 32;

#[derive(Default)]
pub(crate) struct Notices {
    widgets: HashMap<String, String>,
}

impl Notices {
    pub(crate) fn project(&mut self, record: &RpcRecord) -> Option<TimelineFact> {
        if record.kind == "message_end" {
            return message_notice(record.field("message")?);
        }
        let ui = record.kind == "extension_ui_request";
        let kind = if ui {
            record.string("method")?
        } else {
            &record.kind
        };
        if private_kind(kind)
            || matches!(kind, "extension_ui_response" | "setStatus")
            || ["title", "statusKey"]
                .iter()
                .any(|name| record.string(name).is_some_and(private_kind))
            || (ui && expects_extension_reply(record))
            || record.bool("display") == Some(false)
        {
            return None;
        }
        if ui && kind == "setWidget" {
            return self.widget(record);
        }
        let title = record.string("title").and_then(|s| readable(s, MAX_TITLE));
        let body = text_fields(record, &["message", "text", "summary", "content"], false);
        let text = match (title, body) {
            (Some(title), Some(body)) if body != title => {
                let mut text = title + ": ";
                text.push_str(prefix(&body, MAX_TEXT - text.len()));
                text
            }
            (title, body) => body.or(title)?,
        };
        Some(fact(
            kind,
            if ui {
                "extension-ui"
            } else {
                "extension-event"
            },
            text,
        ))
    }

    fn widget(&mut self, record: &RpcRecord) -> Option<TimelineFact> {
        let key = record
            .string("widgetKey")
            .or_else(|| record.string("key"))
            .unwrap_or_default();
        if key.len() > 96 || key.chars().any(char::is_control) || private_kind(key) {
            return None;
        }
        let Some(text) = text_fields(
            record,
            &["widgetLines", "lines", "content", "text", "message"],
            true,
        ) else {
            self.widgets.remove(key);
            return None;
        };
        if self.widgets.get(key) == Some(&text)
            || (self.widgets.len() == MAX_WIDGETS && !self.widgets.contains_key(key))
        {
            return None;
        }
        self.widgets.insert(key.to_owned(), text.clone());
        Some(fact("setWidget", "extension-ui", text))
    }
}

pub(super) fn message_notice(message: &Value) -> Option<TimelineFact> {
    let role = message["role"].as_str()?;
    if role.trim().is_empty()
        || matches!(
            role,
            "system" | "bashExecution" | "compactionSummary" | "branchSummary"
        )
        || message["display"] == false
        || private_kind(role)
        || message["customType"].as_str().is_some_and(private_kind)
    {
        return None;
    }
    let kind = if role == "custom" {
        message["customType"].as_str().unwrap_or("custom-message")
    } else {
        role
    };
    Some(fact(
        kind,
        "custom-message",
        content(&message["content"], false)?,
    ))
}

fn private_kind(kind: &str) -> bool {
    matches!(
        kind,
        crate::protocol::STEER_CUSTOM | TASK_RESULT_TYPE | "pie-subagents-v1"
    ) || [
        "__pie_",
        "pie-side-",
        "pie-mcp-",
        "pie-btw-",
        "pie-permission-",
    ]
    .iter()
    .any(|prefix| kind.starts_with(prefix))
}

fn fact(kind: &str, fallback: &str, text: String) -> TimelineFact {
    TimelineFact::Custom {
        namespace: "pi".into(),
        kind: Some(identifier(kind).unwrap_or(fallback).to_owned()),
        summary: Some(text),
    }
}

fn identifier(s: &str) -> Option<&str> {
    (!s.is_empty()
        && s.len() <= 96
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b)))
    .then_some(s)
}

fn text_fields(record: &RpcRecord, names: &[&str], lines: bool) -> Option<String> {
    names
        .iter()
        .find_map(|name| content(record.field(name)?, lines))
}

fn content(value: &Value, lines: bool) -> Option<String> {
    if let Some(text) = value.as_str() {
        return readable(text, MAX_TEXT);
    }
    let mut text = String::new();
    let parts = value.as_array()?.iter().take(MAX_PARTS);
    for part in parts {
        let Some(raw) = (if part["type"] == "text" {
            part["text"].as_str()
        } else if lines {
            part.as_str()
        } else {
            None
        }) else {
            continue;
        };
        let remaining = MAX_TEXT - text.len() - usize::from(!text.is_empty());
        if remaining == 0 {
            break;
        }
        if let Some(line) = readable(raw, remaining) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&line);
            if text.len() + 1 >= MAX_TEXT {
                break;
            }
        }
    }
    (!text.is_empty()).then_some(text)
}

fn prefix(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max.min(text.len()))]
}

fn readable(raw: &str, max: usize) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.starts_with("data:")
        || raw.starts_with(MCP_SIGN_IN_INPUT)
        || raw.starts_with(MCP_SIGN_IN_NOTICE)
        || (raw.starts_with('{') && raw.ends_with('}'))
        || (raw.ends_with(']')
            && raw.strip_prefix('[').is_some_and(|rest| {
                rest.trim_start().starts_with([
                    '{', '[', '"', ']', '-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9',
                ])
            }))
    {
        return None;
    }
    let head = prefix(raw, 256);
    if (raw.len() > 80
        && head
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_.-".contains(&b)))
        || (raw.len() >= 24 && head.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    let text = prefix(raw, max).replace("\r\n", "\n").replace('\t', " ");
    let text = text.trim_end();
    (!text.is_empty()
        && !text.chars().any(|c| {
            (c.is_control() && c != '\n')
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }))
    .then(|| text.to_owned())
}
