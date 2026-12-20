//! Display-only projection of immutable captures for an authorized subscription.
use super::{blocking, hash};
use crate::{storage::Conversation, tool_privacy::protected};
use anyhow::Result;
use e_runtime::{
    agent::{ActivityState, TimelineFact, ToolActivity, ToolCapability, ToolReference},
    remote_resources::{
        public_preview, public_preview_text, valid_section, Inspection, PreviewBody,
        PreviewSection as Section, Resource, ResourceKey, ResourceKind, MAX_PREVIEW_BYTES,
        MAX_PREVIEW_SECTIONS,
    },
    tool_data::{MutationHunk, ToolPreview, ToolPreviewPrimary as Primary, ToolPreviewSecondary},
    tool_observation::{sensitive, PROTECTED_DETAIL},
    tool_snapshot::ToolSnapshot,
};

pub(crate) async fn read(
    lease: &Conversation,
    snapshot: Option<ToolSnapshot>,
    activity: Option<String>,
    legacy_path: Option<String>,
) -> Result<(Resource, Vec<u8>)> {
    let lease = lease.clone();
    blocking(move || {
        let body = match snapshot {
            Some(snapshot) => match snapshot.load(&lease.store().root, lease.id().as_str()) {
                Ok(facts) => project(&facts, activity.as_deref()),
                Err(_) => withheld(Inspection::Unavailable),
            },
            None => {
                let mut body = withheld(Inspection::Unavailable);
                if let Some(path) =
                    legacy_path.filter(|s| public_preview_text(s) && check(s).is_ok())
                {
                    body.inspection = None;
                    body.preview = ToolPreview {
                        name: "read".into(),
                        primary: Primary::Location { path, lines: None },
                        secondary: None,
                    };
                }
                body
            }
        };
        let mut bytes = serde_json::to_vec(&body)?;
        if bytes.len() > MAX_PREVIEW_BYTES {
            bytes = serde_json::to_vec(&withheld(Inspection::Unavailable))?;
        }
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(|_| anyhow::anyhow!("no entropy"))?;
        let resource = Resource {
            key: ResourceKey {
                id,
                sha256: hash(&bytes),
            },
            kind: ResourceKind::Preview,
            length: bytes.len() as u64,
        };
        Ok((resource, bytes))
    })
    .await
}

fn named(name: &str) -> ToolPreview {
    ToolPreview {
        name: name.into(),
        primary: Primary::Named {
            tool: name.into(),
            server: None,
        },
        secondary: None,
    }
}

fn withheld(status: Inspection) -> PreviewBody {
    let label = if matches!(status, Inspection::Protected) {
        "Protected"
    } else {
        "Unavailable"
    };
    PreviewBody {
        preview: named(label),
        inspection: Some(status),
    }
}

fn project(facts: &[TimelineFact], activity: Option<&str>) -> PreviewBody {
    let [TimelineFact::ToolCall(tool), rest @ ..] = facts else {
        return withheld(Inspection::Unavailable);
    };
    if activity.is_some_and(|id| id != tool.id) {
        return withheld(Inspection::Unavailable);
    }
    match display(tool, rest.first()) {
        Ok(body) => body,
        Err(status) => withheld(status),
    }
}

type Checked<T> = Result<T, Inspection>;

// Also inspect decoded JSON strings. Neither truncation nor formatting may hide a credential.
fn check(text: &str) -> Checked<()> {
    if text.len() > MAX_PREVIEW_BYTES {
        return Err(Inspection::Unavailable);
    }
    if sensitive(text)
        || protected(text)
        || text.contains(PROTECTED_DETAIL)
        || text.contains(['\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{feff}'])
    {
        return Err(Inspection::Protected);
    }
    let lower = text.to_ascii_lowercase();
    if [
        "cookie",
        "credential",
        "ssh-",
        ".ssh",
        ".aws",
        ".kube",
        ".gnupg",
        "private_key",
        "privatekey",
        "private-key",
        "access_key",
        "accesskey",
        "access-key",
        "sessionid",
        "session_id",
        "x-auth",
        "basic ",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "glpat-",
        "akia",
        "passphrase",
        "--auth",
        "auth=",
        "pwd=",
        "session=",
        "_key=",
        "_key:",
        "sshpass",
        " -p ",
        "--pass ",
        "--pass=",
        "printenv",
        "密码",
        "密钥",
        "令牌",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || text
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '+'))
            .any(|word| {
                (word.len() >= 32
                    && word.bytes().any(|b| b.is_ascii_digit())
                    && word.bytes().any(|b| b.is_ascii_alphabetic()))
                    || (word.starts_with("ASIA") && word.len() == 20)
                    || (word.starts_with("eyJ") && word.len() >= 16)
            })
    {
        return Err(Inspection::Protected);
    }
    Ok(())
}

fn json(value: &serde_json::Value) -> Checked<()> {
    match value {
        serde_json::Value::Array(values) => values.iter().try_for_each(json),
        serde_json::Value::Object(values) => values.iter().try_for_each(|(key, value)| {
            check(key)?;
            if matches!(
                key.to_ascii_lowercase().as_str(),
                "auth" | "key" | "pwd" | "pass" | "passphrase" | "signature"
            ) {
                return Err(Inspection::Protected);
            }
            json(value)
        }),
        serde_json::Value::String(text) => check(text),
        _ => Ok(()),
    }
}

#[derive(Default)]
struct Display {
    sections: Vec<(Section, String)>,
    bytes: usize,
    truncated: bool,
}

impl Display {
    fn push(&mut self, section: Section, text: &str) -> Checked<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.bytes += text.len();
        if self.bytes > MAX_PREVIEW_BYTES || self.sections.len() >= MAX_PREVIEW_SECTIONS {
            return Err(Inspection::Unavailable);
        }
        if let Section::Source { path, .. } | Section::Diff { path, .. } = &section {
            check(path)?;
        }
        let plain;
        let text = if section == Section::Terminal && text.contains('\x1b') {
            plain = plain_terminal(text)?;
            &plain
        } else {
            text
        };
        check(text)?;
        if !valid_section(&section, text) {
            return Err(Inspection::Protected);
        }
        if matches!(section, Section::Json) || text.trim_start().starts_with(['{', '[']) {
            match serde_json::from_str(text) {
                Ok(value) => json(&value)?,
                Err(_) if matches!(section, Section::Json) => return Err(Inspection::Unavailable),
                Err(_) => (),
            }
        }
        if !self
            .sections
            .iter()
            .any(|(kind, body)| section == *kind && body == text)
        {
            self.sections.push((section, text.to_owned()));
        }
        Ok(())
    }

    fn hunks(&mut self, values: &[MutationHunk]) -> Checked<()> {
        if values.len() > MAX_PREVIEW_SECTIONS {
            return Err(Inspection::Unavailable);
        }
        for value in values {
            if value.old.as_ref().map_or(0, String::len) + value.new.as_ref().map_or(0, String::len)
                > MAX_PREVIEW_BYTES
            {
                return Err(Inspection::Unavailable);
            }
            let path = value.path.clone().unwrap_or_default();
            if path.len() > 4096 {
                return Err(Inspection::Unavailable);
            }
            self.push(
                Section::Diff {
                    path,
                    start: value.anchor_line.unwrap_or(0).saturating_add(1),
                },
                &value.display_diff(),
            )?;
        }
        Ok(())
    }

    fn reference(&mut self, reference: &ToolReference) -> Checked<()> {
        use ToolReference as R;
        match reference {
            R::Path { path } => self.push(Section::Path, path),
            R::Lines { path, start, lines } => {
                self.push(Section::Path, path)?;
                if lines.len() > 16384 {
                    return Err(Inspection::Unavailable);
                }
                self.push(
                    Section::Source {
                        path: path.clone(),
                        start: *start,
                    },
                    &lines.join("\n"),
                )
            }
            R::Command { command } => self.push(Section::Command, command),
            R::Hunks(values) => self.hunks(values),
            R::Diff { path, diff } => self.push(
                Section::Diff {
                    path: path.clone().unwrap_or_default(),
                    start: 1,
                },
                diff,
            ),
            R::SearchResult { query, matches } => {
                self.push(Section::Plain, query)?;
                if matches.len() > 16384 {
                    return Err(Inspection::Unavailable);
                }
                self.push(Section::Plain, &matches.join("\n"))
            }
            R::Text { text } | R::PlainText { text } => self.push(Section::Plain, text),
            R::Link { .. } | R::Markdown { .. } | R::Custom { .. } => Err(Inspection::Unavailable),
        }
    }
}

// Strip only SGR styling, then check the joined literal. Reject every other terminal action.
fn plain_terminal(mut text: &str) -> Checked<String> {
    let mut plain = String::with_capacity(text.len());
    while let Some((prefix, escape)) = text.split_once('\x1b') {
        plain.push_str(prefix);
        let parameters = escape.strip_prefix('[').ok_or(Inspection::Protected)?;
        text = parameters
            .trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, ';' | ':'))
            .strip_prefix('m')
            .ok_or(Inspection::Protected)?;
    }
    plain.push_str(text);
    Ok(plain)
}

pub(super) fn public_image(tool: &ToolActivity, result: &TimelineFact) -> bool {
    matches!(tool.capability, ToolCapability::Read | ToolCapability::View)
        && display(tool, Some(result)).is_ok()
}

fn display(tool: &ToolActivity, result: Option<&TimelineFact>) -> Checked<PreviewBody> {
    let mut out = Display::default();
    check(&tool.label)?;
    check(&tool.summary)?;
    if let Some(operand) = tool.metadata.as_ref().and_then(|m| m.operand.as_deref()) {
        check(operand)?;
    }
    let name = tool.preview.as_ref().map_or(&tool.label, |p| &p.name);
    if !public_preview_text(name) {
        return Err(Inspection::Protected);
    }
    out.push(Section::Name, name)?;
    let mut location = None;
    let mut base = named(name);
    if let Some(preview) = &tool.preview {
        match &preview.primary {
            Primary::Location { path, lines } => {
                out.push(Section::Path, path)?;
                location = Some((path, lines.as_ref().map_or(1, |l| l.start)));
            }
            Primary::Locations { paths, omitted } => {
                if paths.len() > 32 {
                    return Err(Inspection::Unavailable);
                }
                for path in paths {
                    out.push(Section::Path, path)?;
                }
                out.truncated |= *omitted;
            }
            Primary::Command { command, .. } => out.push(Section::Command, command)?,
            Primary::Named { tool, server } => {
                out.push(Section::Name, tool)?;
                if let Some(server) = server {
                    out.push(Section::Plain, server)?;
                }
            }
            Primary::Search { query, path } => {
                out.push(Section::Plain, query)?;
                if let Some(path) = path {
                    out.push(Section::Path, path)?;
                }
            }
            Primary::Json { source, truncated } => {
                if *truncated {
                    return Err(Inspection::Unavailable);
                }
                out.push(Section::Json, source)?;
            }
        }
        if public_preview(preview) {
            base = preview.clone();
        }
        if let Some(ToolPreviewSecondary::Terminal { output, truncated }) = &preview.secondary {
            out.push(Section::Terminal, output)?;
            out.truncated |= *truncated;
        }
    }
    if let Some(reference) = &tool.reference {
        out.reference(reference)?;
        location = location.or(match reference {
            ToolReference::Path { path } => Some((path, 1)),
            ToolReference::Lines { path, start, .. } => Some((path, *start)),
            _ => None,
        });
    }
    if tool.items.len() > 32 {
        return Err(Inspection::Unavailable);
    }
    for item in &tool.items {
        check(&item.label)?;
        if let ToolReference::Lines { path, start, .. } = &item.reference {
            if location.is_some_and(|(current, _)| current == path) {
                location = Some((path, *start));
            }
        }
        out.reference(&item.reference)?;
    }
    if matches!(tool.capability, ToolCapability::Command)
        && !out.sections.iter().any(|(k, _)| *k == Section::Command)
    {
        return Err(Inspection::Unavailable);
    }
    if out.sections.len() == 1 && !tool.summary.is_empty() && tool.summary != *name {
        out.push(Section::Plain, &tool.summary)?;
    }
    if let Some(TimelineFact::ToolResult {
        output,
        output_truncated,
        mutation_diff,
        mutation_hunks,
        state,
        ..
    }) = result
    {
        if mutation_diff.is_some() || !mutation_hunks.is_empty() {
            check(output)?;
        }
        if let Some(diff) = mutation_diff {
            let path = diff
                .path
                .clone()
                .or_else(|| {
                    out.sections.iter().find_map(|(kind, text)| match kind {
                        Section::Path => Some(text.clone()),
                        Section::Diff { path, .. } if !path.is_empty() => Some(path.clone()),
                        _ => None,
                    })
                })
                .unwrap_or_default();
            out.sections
                .retain(|(kind, _)| !matches!(kind, Section::Diff { .. }));
            out.push(Section::Diff { path, start: 1 }, &diff.source)?;
        } else if !mutation_hunks.is_empty() {
            out.sections
                .retain(|(kind, _)| !matches!(kind, Section::Diff { .. }));
            out.hunks(mutation_hunks)?;
        } else if !output.is_empty() {
            if output.len() > MAX_PREVIEW_BYTES {
                return Err(Inspection::Unavailable);
            }
            let section = match (&tool.capability, location) {
                (ToolCapability::Command, _) => Section::Terminal,
                (
                    ToolCapability::Read | ToolCapability::SkillRead | ToolCapability::View,
                    Some((path, start)),
                ) if *state == ActivityState::Success => Section::Source {
                    path: path.clone(),
                    start,
                },
                (ToolCapability::Read | ToolCapability::SkillRead | ToolCapability::View, None) => {
                    return Err(Inspection::Unavailable)
                }
                _ if output.trim_start().starts_with(['{', '['])
                    && serde_json::from_str::<serde_json::Value>(output).is_ok() =>
                {
                    Section::Json
                }
                _ => Section::Plain,
            };
            out.push(section, output)?;
        }
        out.truncated |= *output_truncated;
    }
    Ok(PreviewBody {
        preview: base,
        inspection: Some(Inspection::Available {
            sections: out.sections,
            truncated: out.truncated,
        }),
    })
}
