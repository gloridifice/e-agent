//! Tool and folded-file projection into public activity rows.

use std::collections::{HashMap, HashSet};

use crate::{
    agent::{
        timeline::{TimelineFact, TimelineRecord, ToolExecutionMetrics},
        tool::{ActivityState as AgentActivityState, ToolCapability, ToolReference},
    },
    display::{ActivityContinuation, ActivityKind, ActivityRow, ActivityState, DisplayId},
    execution_history::ObservedOutputLines,
    transcript_images::{ImageSource, MAX_TILES},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileAction {
    Read,
    View,
    Edit,
    Replace,
    Insert,
    Create,
}

impl FileAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::View => "view",
            Self::Edit => "edit",
            Self::Replace => "replace",
            Self::Insert => "insert",
            Self::Create => "create",
        }
    }

    fn foldable(self) -> bool {
        self != Self::Create
    }
}

#[derive(Debug, Clone)]
pub struct FileItemProjection {
    pub action: FileAction,
    pub call_id: String,
    pub file: String,
    pub ok: Option<bool>,
}

#[derive(Debug, Clone)]
struct FileItem {
    action: FileAction,
    call_id: String,
    file: String,
    ok: Option<bool>,
    execution_metrics: Option<ToolExecutionMetrics>,
    read_images: Vec<ImageSource>,
}

#[derive(Debug, Clone)]
struct ToolCallState {
    row_id: DisplayId,
    start_ms: u64,
    hide_metrics: bool,
    preparing: bool,
    kind: ActivityKind,
    read_images: Vec<ImageSource>,
}

#[derive(Debug, Clone)]
struct FileGroupState {
    id: DisplayId,
    items: Vec<FileItem>,
    start_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolMutation {
    Upsert(ActivityRow),
    MissingResult,
    /// Interaction-only tools have their own Input Page and never enter the
    /// transcript activity surface.
    Ignore,
}

#[derive(Debug, Default)]
pub struct ToolProjectionState {
    calls: HashMap<String, ToolCallState>,
    ignored_calls: HashSet<String>,
    groups: HashMap<DisplayId, FileGroupState>,
    open_group: Option<DisplayId>,
    next_group: u64,
}

impl ToolProjectionState {
    pub fn close_group(&mut self) {
        self.open_group = None;
    }

    pub(crate) fn project_call(
        &mut self,
        identity: Option<&super::identity::Identity>,
        event: &TimelineRecord,
        session_cwd: Option<&str>,
        merge_files: bool,
        now_ms: u64,
        live: bool,
    ) -> Option<ToolMutation> {
        if let TimelineFact::ToolPreparation {
            id,
            name,
            received_chars,
            state,
        } = &event.fact
        {
            self.close_group();
            let row_id = super::identity::activity(identity, id);
            let call = self
                .calls
                .entry(id.clone())
                .or_insert_with(|| ToolCallState {
                    row_id: row_id.clone(),
                    start_ms: now_ms,
                    hide_metrics: true,
                    preparing: true,
                    kind: ActivityKind::Tool,
                    read_images: Vec::new(),
                });
            let mut row = ActivityRow::tool(row_id, name.clone());
            row.state = display_activity_state(*state);
            row.summary = match state {
                AgentActivityState::Failure => "argument generation failed".into(),
                AgentActivityState::Cancelled => "argument generation cancelled".into(),
                _ => format!("generating arguments · {received_chars} chars"),
            };
            row.start_ms = row.state.is_active().then_some(call.start_ms);
            return Some(ToolMutation::Upsert(row));
        }
        let TimelineFact::ToolCall(activity) = &event.fact else {
            return None;
        };
        let call_id = &activity.id;
        if matches!(
            activity.capability,
            ToolCapability::Custom {
                ref namespace,
                ref name
            } if namespace == "interaction" && name == "question"
        ) {
            self.close_group();
            self.ignored_calls.insert(call_id.clone());
            return Some(ToolMutation::Ignore);
        }
        let previous = self.calls.get(call_id);
        let existing_group = previous.and_then(|call| self.groups.get(&call.row_id));
        let keep_standalone =
            previous.is_some_and(|call| !call.preparing) && existing_group.is_none();
        let multi_target = activity.preview.as_ref().is_some_and(|preview| {
            matches!(&preview.primary, e_runtime::tool_data::ToolPreviewPrimary::Locations { paths, omitted } if paths.len() > 1 || *omitted)
        });
        let file = classify_file_call(activity, session_cwd).or_else(|| {
            let item = existing_group?
                .items
                .iter()
                .find(|item| &item.call_id == call_id)?;
            Some((item.action, item.file.clone()))
        });
        let mut pictures = if live {
            session_cwd.map_or_else(Vec::new, |workspace| image_reads(activity, workspace))
        } else {
            Vec::new()
        };
        if let Some((action, path)) = file.as_ref().filter(|(action, _)| {
            existing_group.is_some()
                || (action.foldable() && merge_files && !keep_standalone && !multi_target)
        }) {
            let group_id = if let Some(id) = existing_group
                .map(|group| group.id.clone())
                .or_else(|| self.open_group.clone())
            {
                id
            } else {
                let id = self
                    .calls
                    .get(call_id)
                    .map(|call| call.row_id.clone())
                    .unwrap_or_else(|| {
                        identity
                            .and_then(|identity| identity.scope.activity(call_id))
                            .map_or_else(
                                || {
                                    DisplayId::correlated(
                                        "file-group",
                                        &self.next_group.to_string(),
                                    )
                                },
                                |key| super::identity::display("file-group", key),
                            )
                    });
                self.next_group = self.next_group.wrapping_add(1);
                self.groups.insert(
                    id.clone(),
                    FileGroupState {
                        id: id.clone(),
                        items: Vec::new(),
                        start_ms: now_ms,
                    },
                );
                self.open_group = Some(id.clone());
                id
            };
            let group = self.groups.get_mut(&group_id).expect("open group exists");
            let ok = match activity.state {
                AgentActivityState::Success => Some(true),
                AgentActivityState::Failure | AgentActivityState::Cancelled => Some(false),
                AgentActivityState::Waiting | AgentActivityState::Running => None,
            };
            if let Some(item) = group.items.iter_mut().find(|item| &item.call_id == call_id) {
                if !pictures.is_empty() {
                    renew_paths(&mut pictures, &item.read_images);
                    item.read_images = pictures;
                }
                if ok.is_some() {
                    item.ok = ok;
                }
                item.file.clone_from(path);
                item.action = *action;
            } else {
                group.items.push(FileItem {
                    action: *action,
                    call_id: call_id.clone(),
                    file: path.clone(),
                    ok,
                    execution_metrics: None,
                    read_images: pictures,
                });
            }
            self.calls.insert(
                call_id.clone(),
                ToolCallState {
                    row_id: group_id,
                    start_ms: now_ms,
                    hide_metrics: false,
                    preparing: false,
                    kind: ActivityKind::Tool,
                    read_images: Vec::new(),
                },
            );
            return Some(ToolMutation::Upsert(file_group_row(group, now_ms)));
        }

        self.close_group();
        let (mut label, mut summary, create) = file
            .map(|(action, path)| {
                (
                    action.label().to_owned(),
                    path,
                    action == FileAction::Create,
                )
            })
            .unwrap_or_else(|| (activity.label.clone(), activity.summary.clone(), false));
        let skill = activity.capability == ToolCapability::SkillRead;
        if skill {
            label = "read".into();
            if summary.is_empty() {
                summary = session_cwd
                    .and_then(|cwd| cwd.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next())
                    .filter(|name| !name.is_empty())
                    .unwrap_or("SKILL.md")
                    .to_owned();
            }
        }
        let kind = if skill {
            ActivityKind::Skill
        } else {
            ActivityKind::Tool
        };
        let id = super::identity::activity(identity, call_id);
        let previous = self.calls.get(call_id);
        let start_ms = previous
            .filter(|call| !call.preparing)
            .map_or(now_ms, |call| call.start_ms);
        if let Some(previous) = previous.filter(|_| live) {
            if pictures.is_empty() {
                pictures.clone_from(&previous.read_images);
            } else {
                renew_paths(&mut pictures, &previous.read_images);
            }
        }
        self.calls.insert(
            call_id.clone(),
            ToolCallState {
                row_id: id.clone(),
                start_ms,
                hide_metrics: create || skill,
                preparing: false,
                kind,
                read_images: pictures.clone(),
            },
        );
        let state = display_activity_state(activity.state);
        let mut row = ActivityRow::tool(id, label);
        if state == ActivityState::Success {
            row.read_images = pictures;
        }
        row.kind = kind;
        row.state = state;
        row.summary = summary;
        if skill {
            if let Some(ToolReference::Path { path } | ToolReference::Lines { path, .. }) =
                activity.reference.as_ref()
            {
                row.continuations.push(ActivityContinuation {
                    separator: " ".into(),
                    label: "at".into(),
                    summary: crate::agent::tool::workspace_relative_path(path, session_cwd),
                });
            }
        }
        row.start_ms = state.is_active().then_some(start_ms);
        if !create && !skill && state.is_active() {
            row.output_lines = Some(0);
            row.live_duration_since = std::time::Instant::now().checked_sub(
                std::time::Duration::from_millis(now_ms.saturating_sub(start_ms)),
            );
        }
        Some(ToolMutation::Upsert(row))
    }

    pub fn project_result(&mut self, event: &TimelineRecord, now_ms: u64) -> Option<ToolMutation> {
        let TimelineFact::ToolResult {
            activity_id,
            output,
            state,
            output_truncated,
            execution_metrics,
            ..
        } = &event.fact
        else {
            return None;
        };
        if self.ignored_calls.remove(activity_id) {
            return Some(ToolMutation::Ignore);
        }
        let Some(call) = self.calls.get(activity_id).cloned() else {
            return Some(ToolMutation::MissingResult);
        };
        let ok = matches!(state, AgentActivityState::Success);
        if let Some(group) = self.groups.get_mut(&call.row_id) {
            if let Some(item) = group
                .items
                .iter_mut()
                .find(|item| item.call_id == *activity_id)
            {
                item.ok = Some(ok);
                item.execution_metrics = *execution_metrics;
            }
            return Some(ToolMutation::Upsert(file_group_row(group, now_ms)));
        }

        let mut row = ActivityRow::tool(call.row_id, "tool");
        if ok {
            row.read_images = call.read_images;
        }
        // The existing row supplies label/summary during merge in AppState.
        row.state = display_activity_state(*state);
        row.kind = call.kind;
        row.start_ms = Some(call.start_ms);
        if !call.hide_metrics {
            if let Some(metrics) = execution_metrics {
                row.duration_ms = metrics.duration_ms;
                row.output_lines = metrics.output_lines;
                row.output_lines_truncated = metrics.output_lines_truncated;
            } else {
                row.duration_ms = Some(now_ms.saturating_sub(call.start_ms));
                let lines = ObservedOutputLines::from_output(output, *output_truncated);
                row.output_lines = Some(lines.count);
                row.output_lines_truncated = lines.truncated;
            }
        }
        Some(ToolMutation::Upsert(row))
    }

    pub(crate) fn settle_read_images(&mut self, call_id: &str, ok: bool) -> Vec<ImageSource> {
        let Some(call) = self.calls.get(call_id) else {
            return Vec::new();
        };
        if let Some(group) = self.groups.get_mut(&call.row_id) {
            if let Some(item) = group.items.iter_mut().find(|item| item.call_id == call_id) {
                item.ok = Some(ok);
            }
            group_read_images(group)
        } else if ok {
            call.read_images.clone()
        } else {
            Vec::new()
        }
    }

    pub(crate) fn enrich_group_targets(&mut self, call_id: &str, summary: String) {
        if let Some(item) = self
            .calls
            .get(call_id)
            .and_then(|call| self.groups.get_mut(&call.row_id))
            .and_then(|group| group.items.iter_mut().find(|item| item.call_id == call_id))
        {
            item.file = summary;
        }
    }

    pub fn row_for_call(&self, call_id: &str) -> Option<&DisplayId> {
        self.calls.get(call_id).map(|call| &call.row_id)
    }

    pub(crate) fn is_group_row(&self, id: &DisplayId) -> bool {
        self.groups.contains_key(id)
    }

    pub fn group_items(&self, id: &DisplayId) -> Option<Vec<FileItemProjection>> {
        self.groups.get(id).map(|group| {
            group
                .items
                .iter()
                .map(|item| FileItemProjection {
                    action: item.action,
                    call_id: item.call_id.clone(),
                    file: item.file.clone(),
                    ok: item.ok,
                })
                .collect()
        })
    }
}

fn display_activity_state(state: AgentActivityState) -> ActivityState {
    match state {
        AgentActivityState::Waiting => ActivityState::Waiting,
        AgentActivityState::Running => ActivityState::Running,
        AgentActivityState::Success => ActivityState::Success,
        AgentActivityState::Failure => ActivityState::Failure,
        AgentActivityState::Cancelled => ActivityState::Cancelled,
    }
}

fn group_read_images(group: &FileGroupState) -> Vec<ImageSource> {
    unique_images(
        group
            .items
            .iter()
            .filter(|item| item.ok == Some(true))
            .flat_map(|item| item.read_images.iter().cloned()),
    )
}

fn unique_images(images: impl Iterator<Item = ImageSource>) -> Vec<ImageSource> {
    let mut seen = HashSet::new();
    images
        .filter(|image| seen.insert((image.workspace.clone(), image.reference.target.clone())))
        .take(MAX_TILES)
        .collect()
}

fn renew_paths(pictures: &mut [ImageSource], previous: &[ImageSource]) {
    for picture in pictures {
        if let Some(old) = previous.iter().find(|old| old.same_file(picture)) {
            *picture = old.clone();
        }
    }
}

fn image_reads(activity: &crate::agent::tool::ToolActivity, workspace: &str) -> Vec<ImageSource> {
    if !matches!(
        activity.capability,
        ToolCapability::Read | ToolCapability::View
    ) {
        return Vec::new();
    }
    let images = activity
        .reference
        .iter()
        .chain(activity.items.iter().map(|item| &item.reference))
        .filter_map(|reference| match reference {
            ToolReference::Path { path } | ToolReference::Lines { path, .. } => {
                ImageSource::file(workspace, path)
            }
            _ => None,
        });
    unique_images(images)
}

fn file_group_row(group: &FileGroupState, now_ms: u64) -> ActivityRow {
    let mut row = ActivityRow::tool(group.id.clone(), "files");
    row.read_images = group_read_images(group);
    row.start_ms = Some(group.start_ms);
    let mut items = group.items.iter();
    if let Some(first) = items.next() {
        row.label = first.action.label().into();
        row.summary = first.file.clone();
    }
    row.continuations = items
        .map(|item| ActivityContinuation {
            separator: "; ".into(),
            label: item.action.label().into(),
            summary: item.file.clone(),
        })
        .collect();
    row.state = if group.items.iter().any(|item| item.ok.is_none()) {
        ActivityState::Running
    } else if group.items.iter().all(|item| item.ok == Some(true)) {
        ActivityState::Success
    } else {
        ActivityState::Failure
    };
    if !row.state.is_active() {
        let historical = group
            .items
            .iter()
            .all(|item| item.execution_metrics.is_some());
        row.duration_ms = if historical {
            let start = group
                .items
                .iter()
                .filter_map(|item| {
                    item.execution_metrics
                        .and_then(|metrics| metrics.started_unix_ms)
                })
                .min();
            let end = group
                .items
                .iter()
                .filter_map(|item| {
                    item.execution_metrics
                        .and_then(|metrics| metrics.ended_unix_ms)
                })
                .max();
            start.zip(end).map(|(start, end)| end.saturating_sub(start))
        } else {
            Some(now_ms.saturating_sub(group.start_ms))
        };
    }
    row
}

fn classify_file_call(
    activity: &crate::agent::tool::ToolActivity,
    workspace: Option<&str>,
) -> Option<(FileAction, String)> {
    let action = match activity.capability {
        ToolCapability::Read => FileAction::Read,
        ToolCapability::View => FileAction::View,
        ToolCapability::Edit => FileAction::Edit,
        ToolCapability::Insert => FileAction::Insert,
        ToolCapability::Replace => FileAction::Replace,
        ToolCapability::Create => FileAction::Create,
        _ => return None,
    };
    if let Some(preview) = &activity.preview {
        if let e_runtime::tool_data::ToolPreviewPrimary::Locations { paths, omitted } =
            &preview.primary
        {
            if !activity.summary.is_empty()
                && preview.primary.activity_operand().as_deref() != Some(&activity.summary)
            {
                return Some((action, activity.summary.clone()));
            }
            let first = crate::agent::tool::workspace_relative_path(paths.first()?, workspace);
            let summary = match (paths.len() - 1, *omitted) {
                (_, true) => format!("{first} (+more)"),
                (0, false) => first,
                (n, false) => format!("{first} (+{n})"),
            };
            return Some((action, summary));
        }
    }
    let path = match activity.reference.as_ref()? {
        ToolReference::Path { path } | ToolReference::Lines { path, .. } => path,
        ToolReference::Diff {
            path: Some(path), ..
        } => path,
        ToolReference::Hunks(hunks) => {
            let path = hunks.first()?.path.as_ref()?;
            if !hunks
                .iter()
                .all(|hunk| hunk.path.as_deref() == Some(path.as_str()))
            {
                return None;
            }
            path
        }
        _ => return None,
    };
    Some((
        action,
        crate::agent::tool::workspace_relative_path(path, workspace),
    ))
}

#[cfg(test)]
mod tests {
    use crate::{
        agent::tool::{ActivityState, ToolActivity},
        preview::MutationHunk,
    };

    use super::*;

    fn edit_with_hunks(paths: &[Option<&str>]) -> ToolActivity {
        ToolActivity {
            metadata: None,
            id: "edit-1".into(),
            capability: ToolCapability::Edit,
            label: "edit".into(),
            summary: "edit".into(),
            state: ActivityState::Running,
            reference: Some(ToolReference::Hunks(
                paths
                    .iter()
                    .map(|path| MutationHunk {
                        path: path.map(str::to_owned),
                        old: Some("old".into()),
                        new: Some("new".into()),
                        anchor_line: None,
                    })
                    .collect(),
            )),
            items: Vec::new(),
            preview: None,
        }
    }

    #[test]
    fn single_path_hunks_are_file_activities() {
        let activity = edit_with_hunks(&[Some(r"G:\repo\src\lib.rs"), Some(r"G:\repo\src\lib.rs")]);
        assert_eq!(
            classify_file_call(&activity, Some(r"G:\repo")),
            Some((FileAction::Edit, "src/lib.rs".into()))
        );
    }

    fn record(fact: TimelineFact) -> TimelineRecord {
        TimelineRecord {
            sequence: None,
            time_ms: None,
            surface: None,
            source_sequences: Vec::new(),
            fact,
        }
    }

    #[test]
    fn skill_reads_do_not_fold_and_keep_identity_on_settlement() {
        let mut projection = ToolProjectionState::default();
        for (id, name, cwd, expected) in [
            ("named", "review", None, "review"),
            ("bare", "", Some(r"C:\skills\audit"), "audit"),
            ("unknown", "", None, "SKILL.md"),
        ] {
            let mut activity = edit_with_hunks(&[Some("SKILL.md")]);
            activity.id = id.into();
            activity.capability = ToolCapability::SkillRead;
            activity.summary = name.into();
            activity.reference = Some(ToolReference::Path {
                path: "SKILL.md".into(),
            });
            let ToolMutation::Upsert(row) = projection
                .project_call(
                    None,
                    &record(TimelineFact::ToolCall(activity)),
                    cwd,
                    true,
                    10,
                    false,
                )
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(row.kind, ActivityKind::Skill);
            assert_eq!(row.label, "read");
            assert_eq!(row.summary, expected);
            assert_eq!(
                row.continuations,
                vec![ActivityContinuation {
                    separator: " ".into(),
                    label: "at".into(),
                    summary: "SKILL.md".into(),
                }]
            );
            assert!(row.output_lines.is_none());
            assert!(row.live_duration_since.is_none());
            assert!(projection.group_items(&row.id).is_none());
            for state in [ActivityState::Success, ActivityState::Failure] {
                let ToolMutation::Upsert(settled) = projection
                    .project_result(
                        &record(TimelineFact::ToolResult {
                            activity_id: id.into(),
                            output: "contents".into(),
                            state,
                            output_truncated: false,
                            execution_metrics: None,
                            starts_thinking: false,
                            mutation_diff: None,
                            mutation_hunks: Vec::new(),
                        }),
                        20,
                    )
                    .unwrap()
                else {
                    panic!()
                };
                assert_eq!(settled.id, row.id);
                assert_eq!(settled.kind, ActivityKind::Skill);
                assert_eq!(
                    settled.state == super::ActivityState::Failure,
                    state == ActivityState::Failure
                );
                assert!(settled.duration_ms.is_none());
                assert!(settled.output_lines.is_none());
            }
        }
    }

    #[test]
    fn transcript_images_only_include_successful_live_reads_in_call_order() {
        for live in [true, false] {
            let mut projection = ToolProjectionState::default();
            let mut group = None;
            for (id, path) in [
                ("a", "wide.png"),
                ("b", "tall.webp"),
                ("c", "wide.png"),
                ("d", "failed.jpg"),
            ] {
                let activity = crate::agent::tool::ToolActivity {
                    metadata: None,
                    id: id.into(),
                    capability: ToolCapability::Read,
                    label: "Read".into(),
                    summary: String::new(),
                    state: ActivityState::Running,
                    reference: Some(ToolReference::Path { path: path.into() }),
                    items: Vec::new(),
                    preview: None,
                };
                let Some(ToolMutation::Upsert(row)) = projection.project_call(
                    None,
                    &record(TimelineFact::ToolCall(activity)),
                    Some("/workspace"),
                    true,
                    0,
                    live,
                ) else {
                    panic!()
                };
                assert_eq!(row.id, *group.get_or_insert(row.id.clone()));
                assert!(row.read_images.is_empty());
            }
            for (id, ok) in [("d", false), ("c", true), ("b", true), ("a", true)] {
                let Some(ToolMutation::Upsert(row)) = projection.project_result(
                    &record(TimelineFact::ToolResult {
                        activity_id: id.into(),
                        output: String::new(),
                        state: if ok {
                            ActivityState::Success
                        } else {
                            ActivityState::Failure
                        },
                        output_truncated: false,
                        execution_metrics: None,
                        starts_thinking: false,
                        mutation_diff: None,
                        mutation_hunks: Vec::new(),
                    }),
                    10,
                ) else {
                    panic!()
                };
                assert_eq!(Some(&row.id), group.as_ref());
                if id == "a" || !live {
                    let paths = row
                        .read_images
                        .iter()
                        .map(|image| image.reference.target.as_ref())
                        .collect::<Vec<_>>();
                    assert_eq!(
                        paths,
                        if live {
                            vec!["wide.png", "tall.webp"]
                        } else {
                            vec![]
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn folded_historical_files_use_trace_span() {
        let mut projection = ToolProjectionState::default();
        let mut first = edit_with_hunks(&[Some("a.rs")]);
        first.id = "first".into();
        let mut second = edit_with_hunks(&[Some("b.rs")]);
        second.id = "second".into();
        projection.project_call(
            None,
            &record(TimelineFact::ToolCall(first)),
            None,
            true,
            9_000,
            false,
        );
        projection.project_call(
            None,
            &record(TimelineFact::ToolCall(second)),
            None,
            true,
            9_000,
            false,
        );
        let result = |id: &str, start, end| {
            record(TimelineFact::ToolResult {
                activity_id: id.into(),
                output: "ignored".into(),
                state: ActivityState::Success,
                output_truncated: false,
                execution_metrics: Some(ToolExecutionMetrics {
                    exit_code: None,
                    duration_ms: Some(end - start),
                    output_lines: Some(1),
                    output_lines_truncated: false,
                    started_unix_ms: Some(start),
                    ended_unix_ms: Some(end),
                }),
                starts_thinking: false,
                mutation_diff: None,
                mutation_hunks: Vec::new(),
            })
        };
        projection.project_result(&result("first", 100, 200), 9_001);
        let ToolMutation::Upsert(row) = projection
            .project_result(&result("second", 300, 500), 9_002)
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(row.duration_ms, Some(400));
    }

    #[test]
    fn pathless_or_multi_path_hunks_are_not_one_file_activity() {
        assert!(classify_file_call(&edit_with_hunks(&[None]), None).is_none());
        assert!(
            classify_file_call(&edit_with_hunks(&[Some("a.rs"), Some("b.rs")]), None).is_none()
        );
    }
}
