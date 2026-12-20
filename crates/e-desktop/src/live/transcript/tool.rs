use e_runtime::{
    agent::{ToolActivity, ToolCapability, ToolReference},
    tool_data::{MutationDiff, MutationHunk, ToolPreviewPrimary as Primary, ToolPreviewSecondary},
};

use crate::port::{Section, ToolDetail};

pub(super) fn images(tool: &ToolActivity) -> std::sync::Arc<[crate::port::ReadImage]> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if !matches!(tool.capability, ToolCapability::Read | ToolCapability::View) {
        return Default::default();
    }
    let references = tool
        .reference
        .iter()
        .chain(tool.items.iter().map(|item| &item.reference))
        .filter_map(|r| match r {
            ToolReference::Path { path } | ToolReference::Lines { path, .. } => Some(path),
            _ => None,
        });
    // IPC compacts the item list but retains structured locations.
    let locations = match tool.preview.as_ref().map(|p| &p.primary) {
        Some(Primary::Location { path, .. }) => std::slice::from_ref(path),
        Some(Primary::Locations { paths, .. }) => paths.as_slice(),
        _ => &[],
    };
    let mut seen = std::collections::HashSet::new();
    references
        .chain(locations)
        .filter(|p| {
            p.len() <= 4096
                && image::ImageFormat::from_path(p).is_ok_and(crate::attachments::image_format)
                && seen.insert(*p)
        })
        .take(32)
        .map(|path| crate::port::ReadImage {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            path: path.clone(),
        })
        .collect()
}

pub(super) fn call(tool: &ToolActivity) -> ToolDetail {
    let mut detail = ToolDetail {
        skill_read: (tool.capability == ToolCapability::SkillRead).then(|| tool.summary.clone()),
        ..ToolDetail::default()
    };
    let primary = tool.preview.as_ref().map(|p| &p.primary);
    let location = match (primary, &tool.reference) {
        (
            Some(Primary::Location {
                path,
                lines: Some(lines),
            }),
            _,
        ) => Some((path, lines.start)),
        (_, Some(ToolReference::Lines { path, start, .. })) => Some((path, *start)),
        (Some(Primary::Location { path, .. }), _) | (_, Some(ToolReference::Path { path })) => {
            Some((path, 1))
        }
        _ => None,
    };
    if matches!(
        tool.capability,
        ToolCapability::Read | ToolCapability::View | ToolCapability::SkillRead
    ) && let Some((path, start)) = location
    {
        detail.result = Section::Source {
            path: path.clone(),
            start,
        };
    } else if matches!(tool.capability, ToolCapability::Command) {
        detail.result = Section::Terminal;
    }
    primary_sections(&mut detail, primary, tool.reference.as_ref());
    for item in &tool.items {
        detail.push(Section::Name, &item.label);
        reference_text(&mut detail, &item.reference);
    }
    if let Some(ToolPreviewSecondary::Terminal { output, truncated }) =
        tool.preview.as_ref().and_then(|p| p.secondary.as_ref())
    {
        detail.push(Section::Terminal, output);
        if *truncated {
            detail.push(
                Section::Plain,
                crate::i18n::tr("[输出已截断]", "[Output truncated]"),
            );
        }
    }
    if detail.raw.trim().is_empty() {
        detail.push(Section::Plain, &tool.summary);
    }
    detail
}

pub(crate) fn remote_preview(bytes: &[u8]) -> Result<ToolDetail, &'static str> {
    use crate::i18n::tr;
    let unavailable = tr("主机未提供预览", "Preview unavailable on host");
    use e_runtime::remote_resources::{
        Inspection, MAX_PREVIEW_BYTES, MAX_PREVIEW_SECTIONS, PreviewBody, public_preview,
        valid_section,
    };
    if bytes.len() > MAX_PREVIEW_BYTES {
        return Err(unavailable);
    }
    let PreviewBody {
        preview,
        inspection,
    } = serde_json::from_slice(bytes).map_err(|_| unavailable)?;
    if !public_preview(&preview) {
        return Err(unavailable);
    }
    let mut detail = ToolDetail::default();
    match inspection {
        None => primary_sections(&mut detail, Some(&preview.primary), None),
        Some(Inspection::Unavailable) => return Err(unavailable),
        Some(Inspection::Protected) => {
            return Err(tr(
                "主机已保护敏感信息",
                "Sensitive information protected by host",
            ));
        }
        Some(Inspection::Available {
            sections,
            truncated,
        }) => {
            if sections.is_empty() || sections.len() > MAX_PREVIEW_SECTIONS {
                return Err(unavailable);
            }
            for (kind, text) in sections {
                if !valid_section(&kind, &text) {
                    return Err(unavailable);
                }
                detail.push(kind, &text);
            }
            if truncated {
                detail.push(
                    Section::Plain,
                    crate::i18n::tr("[输出已截断]", "[Output truncated]"),
                );
            }
        }
    }
    (!detail.sections.is_empty())
        .then_some(detail)
        .ok_or(unavailable)
}

fn primary_sections(
    detail: &mut ToolDetail,
    primary: Option<&Primary>,
    reference: Option<&ToolReference>,
) {
    match (primary, reference) {
        (Some(Primary::Json { source, .. }), _) => detail.push(Section::Json, source),
        (Some(Primary::Command { command, .. }), _) => {
            detail.push(Section::Command, command);
            detail.result = Section::Terminal;
        }
        (_, Some(reference @ (ToolReference::Diff { .. } | ToolReference::Hunks(_)))) => {
            reference_text(detail, reference)
        }
        (_, Some(reference @ ToolReference::Lines { lines, .. })) if !lines.is_empty() => {
            reference_text(detail, reference)
        }
        (Some(Primary::Location { path, .. }), _) => detail.push(Section::Path, path),
        (Some(Primary::Locations { paths, omitted }), _) => {
            for path in paths {
                detail.push(Section::Path, path);
            }
            if *omitted {
                detail.push(Section::Plain, "…");
            }
        }
        (Some(Primary::Search { query, path }), reference) => {
            detail.push(Section::Plain, query);
            if let Some(path) = path {
                detail.push(Section::Path, path);
            }
            if let Some(ToolReference::SearchResult { matches, .. }) = reference {
                detail.push(Section::Plain, &matches.join("\n"));
            }
        }
        (Some(Primary::Named { tool, server }), _) => {
            detail.push(Section::Name, tool);
            if let Some(server) = server {
                detail.push(Section::Plain, server);
            }
        }
        (None, Some(reference)) => reference_text(detail, reference),
        (None, None) => {}
    }
}

fn reference_text(detail: &mut ToolDetail, value: &ToolReference) {
    match value {
        ToolReference::Path { path } => detail.push(Section::Path, path),
        ToolReference::Link { url, .. } => detail.push(Section::Path, url),
        ToolReference::Text { text }
        | ToolReference::PlainText { text }
        | ToolReference::Markdown { source: text }
        | ToolReference::Custom { value: text, .. } => detail.push(Section::Plain, text),
        ToolReference::Diff { path, diff } => detail.push(
            Section::Diff {
                path: path.clone().unwrap_or_default(),
                start: 1,
            },
            diff,
        ),
        ToolReference::Command { command } => detail.push(Section::Command, command),
        ToolReference::Lines { path, lines, .. } if lines.is_empty() => {
            detail.push(Section::Path, path)
        }
        ToolReference::Lines { path, start, lines } => detail.push(
            Section::Source {
                path: path.clone(),
                start: *start,
            },
            &lines.join("\n"),
        ),
        ToolReference::SearchResult { query, matches } => {
            detail.push(Section::Plain, query);
            detail.push(Section::Plain, &matches.join("\n"));
        }
        ToolReference::Hunks(values) => hunks(detail, values),
    }
}

pub(super) fn mutation(diff: Option<MutationDiff>, values: &[MutationHunk]) -> ToolDetail {
    let mut detail = ToolDetail::default();
    if let Some(diff) = diff {
        detail.push(
            Section::Diff {
                path: diff.path.unwrap_or_default(),
                start: 1,
            },
            &diff.source,
        );
    } else {
        hunks(&mut detail, values);
    }
    detail
}

fn hunks(detail: &mut ToolDetail, values: &[MutationHunk]) {
    for value in values {
        detail.push(
            Section::Diff {
                path: value.path.clone().unwrap_or_default(),
                start: value.anchor_line.unwrap_or(0).saturating_add(1),
            },
            &value.display_diff(),
        );
    }
}
