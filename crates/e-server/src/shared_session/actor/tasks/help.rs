use super::{Actor, BackendId, Bridge, ExecutionBoundary, Parent, Targets, DELEGATION_BATCH_LIMIT};
use crate::{
    delegation::{HelpQuery, HelpRequest},
    storage::{COMMAND_LIMIT, WATCH_LIMIT},
};
use anyhow::ensure;
use serde_json::{json, Value};

#[derive(Default)]
struct Snapshot {
    delegation: Option<Value>,
    commands: Option<i64>,
}

impl Actor {
    pub(super) async fn tool_help(
        &self,
        bridge: &Bridge,
        parent: &Parent,
        request: HelpRequest,
    ) -> anyhow::Result<Value> {
        let mut snapshot = Snapshot::default();
        let queries = match request {
            HelpRequest::Single(query) => {
                return self
                    .lookup_help(bridge, parent, &query, &mut snapshot)
                    .await
            }
            HelpRequest::Batch(queries) => queries,
        };
        let mut results = Vec::with_capacity(queries.len());
        for query in queries {
            let mut entry = json!(query);
            match self
                .lookup_help(bridge, parent, &query, &mut snapshot)
                .await
            {
                Ok(help) => entry["help"] = help,
                Err(error) => entry["error"] = json!(error.to_string()),
            }
            results.push(entry);
        }
        let mut response = json!({});
        response["results"] = Value::Array(results);
        Ok(response)
    }

    async fn lookup_help(
        &self,
        bridge: &Bridge,
        parent: &Parent,
        query: &HelpQuery,
        snapshot: &mut Snapshot,
    ) -> anyhow::Result<Value> {
        let name = query.name.as_str();
        if name == "e_memory" {
            ensure!(
                (self.bot.is_some() || self.ordinary_tool_run()) && self.memory_run(),
                "Project memory is unavailable on this turn"
            );
        }
        if self.last_assignment.is_some() {
            let allowed = match name {
                "e_delegate" | "e_task_status" | "e_task_cancel" => self
                    .assignment
                    .as_ref()
                    .is_some_and(|job| job.permits_children(parent, self.tasks.active_callback())),
                "e_delegate_batch" | "e_spawn_session" | "e_command" | "e_command_status"
                | "e_command_cancel" => false,
                _ => true,
            };
            ensure!(allowed, "Tool unavailable for this project role");
        }
        let mut help = bridge.catalog().help(name, query.operation.as_deref())?;
        let lease = self.lease.as_ref().expect("committed lease");
        match name {
            "e_delegate" | "e_delegate_batch" => {
                let details = if let Some(details) = &snapshot.delegation {
                    details
                } else {
                    let mut details = bridge.targets.delegation_help(
                        self.backend,
                        lease.active_task_count().await?,
                        |backend| {
                            Ok(self
                                .child_launch(
                                    backend,
                                    self.cwd.clone(),
                                    None,
                                    ExecutionBoundary::Native,
                                )?
                                .executable_available())
                        },
                    );
                    if self.assignment.is_some() {
                        details["fields"] = help["fields"].take();
                        details = self.assignment_help(details).await?;
                    } else {
                        details["delegate_batch_limit"] = json!(DELEGATION_BATCH_LIMIT);
                    }
                    snapshot.delegation.insert(details)
                };
                help.as_object_mut()
                    .unwrap()
                    .extend(details.as_object().unwrap().clone());
            }
            "e_command" => {
                if snapshot.commands.is_none() {
                    snapshot.commands = Some(lease.active_commands().await?);
                }
                help["commands"] = json!({"active":snapshot.commands,"limit":COMMAND_LIMIT});
            }
            "e_spawn_session" => {
                help["session_targets"] = json!(Targets::SESSIONS.map(BackendId::name))
            }
            "e_session_watch" => help["watch_limit"] = json!(WATCH_LIMIT),
            _ => {}
        }
        Ok(help)
    }
}
