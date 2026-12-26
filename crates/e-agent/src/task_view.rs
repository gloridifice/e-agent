use e_agent::storage::{AppTask, LocalRecord, TaskDetails};

fn line(task: &AppTask) -> String {
    let mut line = format!(
        "{} {} · {} / {}{}",
        e_server::delegation::label(&task.id, &task.target_agent),
        task.id.as_str(),
        task.child_state.as_str(),
        task.delivery_state.as_str(),
        if task.dismissed_unix_ms.is_some() {
            " (dismissed)"
        } else {
            ""
        },
    );
    if task.target_agent == e_agent::storage::WATCH_TARGET {
        if let Ok(meta) = serde_json::from_str::<serde_json::Value>(&task.prompt_summary) {
            line.push_str(&format!(
                " · ◉ {}",
                meta["title"].as_str().unwrap_or_default()
            ));
        }
    } else if let Some(workspace) = &task.workspace {
        line.push_str(&format!(" · {workspace}"));
    }
    if let Some(child) = &task.child_conversation {
        line.push_str(&format!(" · child {}", child.as_str()));
    }
    line
}

pub(crate) fn list(tasks: &[AppTask]) -> String {
    if tasks.is_empty() {
        return "No application tasks (native Pi tasks are separate).".into();
    }
    let mut lines = vec!["Application tasks (native Pi tasks are separate):".into()];
    lines.extend(tasks.iter().map(line));
    lines.push("Use /tasks show <task-id> to read the result and recent child history.".into());
    lines.join("\n")
}

pub(crate) async fn show(
    state_dir: &std::path::Path,
    TaskDetails { task, history }: TaskDetails,
) -> anyhow::Result<String> {
    let mut details = line(&task);
    if task.target_agent == e_agent::storage::WATCH_TARGET {
        let data = task
            .result_summary
            .as_deref()
            .unwrap_or(&task.prompt_summary);
        return Ok(format!(
            "{details}\n{data}\n/tasks cancel {} cancels only this pending watch.",
            task.id.as_str()
        ));
    }
    if task.target_agent == "command" {
        details.push_str(&format!("\nCommand: {}", task.prompt_summary));
        if let Some(result) = task
            .result_summary
            .as_deref()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        {
            details.push_str(&format!(
                "\nExit: {} · {}\nLog: {}\n{}",
                result["exit_code"],
                result["elapsed_ms"]
                    .as_u64()
                    .map_or_else(|| "--".into(), e_runtime::format_duration_ms),
                result["log"].as_str().unwrap_or_default(),
                result["output"].as_str().unwrap_or_default()
            ));
        } else if let Ok(log) = e_server::delegation::command_log(state_dir, &task, None).await {
            details.push_str(&format!(
                "\nLog: {}\n{}",
                log["path"].as_str().unwrap_or_default(),
                log["output"].as_str().unwrap_or_default()
            ));
        }
        if let Some(error) = task.error_reason {
            details.push_str(&format!("\nError: {error}"));
        }
        return Ok(details);
    }
    if let Some(result) = task.result_summary {
        details.push_str(&format!("\nResult:\n{result}"));
    }
    if let Some(error) = task.error_reason {
        details.push_str(&format!("\nError:\n{error}"));
    }
    let Some(child) = task.child_conversation else {
        details.push_str("\nThis task has no saved child history.");
        return Ok(details);
    };
    let id = child.as_str();
    details.push_str(&format!("\n\nRecent child history (read-only): {id}\nFull history (same state root): e history read {id}"));
    let page = match history {
        Ok(Some(page)) => page,
        Ok(None) => {
            details.push_str("\nChild history is unavailable.");
            return Ok(details);
        }
        Err(error) => {
            details.push_str(&format!("\nCould not read recent child history: {error}"));
            return Ok(details);
        }
    };
    let mut lines = Vec::new();
    let mut remaining = 12 * 1024;
    for (_, entry) in page.entries.into_iter().rev() {
        let LocalRecord::Captured(record) = entry else {
            continue;
        };
        let mut line = serde_json::to_string(&record.content)?;
        if line.len() > remaining {
            line.truncate(line.floor_char_boundary(remaining));
            line.push_str(" …");
            lines.push(line);
            break;
        }
        remaining -= line.len();
        lines.push(line);
    }
    if lines.is_empty() {
        details.push_str("\nNo transcript entries have been captured yet.");
    }
    for line in lines.into_iter().rev() {
        details.push('\n');
        details.push_str(&line);
    }
    Ok(details)
}
