//! Service-owned preferences; never consult the execution directory.
use anyhow::{ensure, Context, Result};
use e_runtime::{
    operation::{Attempt, DecisionKey, DecisionKind},
    ApprovalDecision, ApprovalKey, ApprovalReason, OperationId, PermissionLevel as Level,
    Permissions, ToolOperation,
};
use std::{
    fs,
    path::{Path, PathBuf},
};
mod live;
pub(crate) use live::Policy;
pub(crate) mod registry;
use tokio::sync::watch;
use toml_edit::{value, DocumentMut, Item, Table};

// A native withdrawal belongs to the opener. A tool receipt can instead be
// terminal evidence for the exact answer operation reserved for this review.
pub(crate) fn closes_approval(
    pending: &DecisionKey,
    answer: Option<OperationId>,
    source: Attempt,
    key: &ApprovalKey,
) -> bool {
    pending.owner.binding == key.binding
        && pending.request == key.request_id
        && pending.kind != DecisionKind::Questions
        && (source == pending.owner
            || (matches!(
                pending.kind,
                DecisionKind::Tool | DecisionKind::BackgroundTool
            ) && source.binding == pending.owner.binding
                && source.run == pending.owner.run
                && Some(source.operation) == answer))
}

pub(crate) fn path() -> Result<PathBuf> {
    let root = crate::storage::config_root()
        .filter(|p| p.is_absolute())
        .context("No user configuration directory")?;
    if let Some(dir) = std::env::var_os("EAGENT_CONFIG_DIR") {
        ensure!(
            Path::new(&dir).is_absolute(),
            "Invalid user configuration directory"
        );
    }
    Ok(root.join("config.toml"))
}

fn level(item: &Item) -> Result<Level> {
    item.as_str()
        .and_then(Level::parse)
        .context("Invalid permission level")
}
fn read(path: &Path, id: &str) -> Result<(DocumentMut, Permissions)> {
    let source = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && fs::symlink_metadata(path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            String::new()
        }
        Err(_) => anyhow::bail!("Cannot read permission settings"),
    };
    let doc: DocumentMut = source
        .parse()
        .map_err(|_| anyhow::anyhow!("Invalid config.toml; automatic approval disabled"))?;
    let mut state = Permissions::default();
    if let Some(item) = doc.get("permissions") {
        let table = item
            .as_table_like()
            .context("Invalid [permissions] table")?;
        ensure!(
            table
                .iter()
                .all(|(k, _)| matches!(k, "level" | "auto_approve" | "sessions")),
            "Unknown permission setting"
        );
        state.global = match (table.get("level"), table.get("auto_approve")) {
            (Some(item), None) => level(item)?,
            (None, Some(old)) => {
                if old.as_bool().context("Invalid permissions.auto_approve")? {
                    Level::Automatic
                } else {
                    Level::Manual
                }
            }
            (None, None) => Level::Full,
            _ => anyhow::bail!("Conflicting permission settings"),
        };
        if let Some(sessions) = table.get("sessions") {
            for (key, item) in sessions
                .as_table_like()
                .context("Invalid session permissions")?
                .iter()
            {
                crate::storage::ConversationId::parse(key)
                    .context("Invalid session permission ID")?;
                let value = level(item)?;
                if key == id {
                    state.session = Some(value)
                }
            }
        }
    }
    Ok((doc, state))
}
pub(crate) fn preference() -> Result<Level> {
    Ok(read(&path()?, "")?.1.global)
}
pub(crate) fn current(id: &str) -> Permissions {
    path()
        .and_then(|path| read(&path, id))
        .map(|(_, state)| state)
        .unwrap_or(Permissions {
            global: Level::Manual,
            session: None,
        })
}
static CHANGES: std::sync::LazyLock<watch::Sender<()>> =
    std::sync::LazyLock::new(|| watch::channel(()).0);
pub(crate) fn subscribe() -> watch::Receiver<()> {
    CHANGES.subscribe()
}
pub(crate) fn save(session: Option<&str>, level: Option<Level>) -> Result<()> {
    live::edit(session, level)?;
    CHANGES.send_replace(());
    Ok(())
}
fn save_at(path: &Path, session: Option<&str>, level: Option<Level>) -> Result<()> {
    let edit = crate::storage::ConfigEdit::begin(path)?;
    let (mut doc, state) = read(path, session.unwrap_or_default())?;
    let table = doc
        .entry("permissions")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .context("Invalid permissions")?;
    table.remove("auto_approve");
    let global = if session.is_some() {
        state.global
    } else {
        level.context("Missing default permission")?
    };
    table.insert("level", value(global.name()));
    if let Some(id) = session {
        if !table.contains_key("sessions") {
            table.insert("sessions", Item::Table(Table::new()));
        }
        let sessions = table
            .get_mut("sessions")
            .and_then(Item::as_table_like_mut)
            .context("Invalid session permissions")?;
        if let Some(level) = level {
            sessions.insert(id, value(level.name()));
        } else {
            sessions.remove(id);
        }
    }
    edit.persist(&doc.to_string())?;
    Ok(())
}

pub(crate) struct Broker(Level);
impl Broker {
    pub(crate) fn for_session(id: &str) -> Self {
        Self(current(id).effective())
    }
    pub(crate) fn allows_history_field(&self) -> bool {
        self.0 == Level::Full
    }
    pub(crate) fn decide(
        &self,
        operation: Option<&ToolOperation>,
    ) -> Result<ApprovalDecision, ApprovalReason> {
        match (self.0, operation) {
            (Level::Full, Some(_)) => Ok(ApprovalDecision::Approve),
            (_, Some(ToolOperation::CurrentRequestOnly)) => Ok(ApprovalDecision::Deny),
            (Level::Manual, _) => Err(ApprovalReason::ManualPolicy),
            (_, None) => Err(ApprovalReason::UnverifiedOperation),
            (Level::Automatic, Some(ToolOperation::Command { exact: false, .. })) => {
                Err(ApprovalReason::UnverifiedCommand)
            }
            (Level::Automatic, Some(ToolOperation::Command { line, exact: true })) => {
                if matches!(
                    line.as_str(),
                    "pwd" | "whoami" | "hostname" | "Get-Location" | "/bin/pwd" | "/usr/bin/whoami"
                ) {
                    Ok(ApprovalDecision::Approve)
                } else {
                    Err(ApprovalReason::OutsideInspectionAllowlist)
                }
            }
            (Level::Automatic, Some(_)) => Err(ApprovalReason::NativeReview),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_agent_acp::permission::{Acp, AcpCall, Handler};
    #[test]
    fn permission_broker_requires_operation_and_exact_inspection_evidence() {
        for (line, exact, automatic) in [
            ("pwd", true, true),
            ("pwd", false, false),
            ("pwd && echo more", true, false),
            ("whoami > file", true, false),
            ("Get-ChildItem -Path .", false, false),
        ] {
            let op = Acp.operation(AcpCall {
                kind: Some("execute"),
                command: Some(line),
                exact,
                mcp: false,
            });
            assert_eq!(
                Broker(Level::Automatic).decide(op.as_ref()),
                if automatic {
                    Ok(ApprovalDecision::Approve)
                } else if exact {
                    Err(ApprovalReason::OutsideInspectionAllowlist)
                } else {
                    Err(ApprovalReason::UnverifiedCommand)
                },
                "{line}"
            );
            assert_eq!(
                Broker(Level::Full).decide(op.as_ref()),
                Ok(ApprovalDecision::Approve)
            );
            assert_eq!(
                Broker(Level::Manual).decide(op.as_ref()),
                Err(ApprovalReason::ManualPolicy)
            );
        }
        for options in [
            serde_json::json!([{"kind":"allow_always","optionId":"yes"}]),
            serde_json::json!([{"kind":"allow_once","optionId":"a"},{"kind":"allow_once","optionId":"b"}]),
            serde_json::json!([{"kind":"allow_once","optionId":"a"},{"kind":"reject_once","optionId":"a"}]),
        ] {
            assert!(Acp::choices(&options).is_none());
        }
    }
    #[test]
    fn permission_only_full_trusts_the_current_acp_operands() {
        let changed = Acp::correlate(Some(ToolOperation::Read), true).unwrap();
        assert_eq!(
            Broker(Level::Full).decide(changed.as_ref()),
            Ok(ApprovalDecision::Approve)
        );
        for level in [Level::Automatic, Level::Manual] {
            assert_eq!(
                Broker(level).decide(changed.as_ref()),
                Ok(ApprovalDecision::Deny)
            );
        }
        assert!(Acp::correlate(None, true).is_err());
        assert_eq!(
            Broker(Level::Full).decide(None),
            Err(ApprovalReason::UnverifiedOperation)
        );
    }
    #[test]
    fn permission_edits_are_locked_preserving_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let id = "0123456789abcdef0123456789abcdef";
        let other = "fedcba9876543210fedcba9876543210";
        assert_eq!(read(&path, id).unwrap().1.effective(), Level::Full);
        for (old, expected) in [(true, Level::Automatic), (false, Level::Manual)] {
            fs::write(
                &path,
                format!(
                    "# private\n[custom]\nname = 'keep'\n[permissions]\nauto_approve = {old}\n"
                ),
            )
            .unwrap();
            save_at(&path, Some(id), Some(Level::Full)).unwrap();
            assert_eq!(read(&path, other).unwrap().1.effective(), expected);
            save_at(&path, None, Some(Level::Manual)).unwrap();
            assert_eq!(read(&path, id).unwrap().1.effective(), Level::Full);
            save_at(&path, Some(id), None).unwrap();
            assert_eq!(read(&path, id).unwrap().1.effective(), Level::Manual);
            let lock = crate::storage::ConfigEdit::begin(&path).unwrap();
            assert!(save_at(&path, None, Some(Level::Full)).is_err());
            drop(lock);
            assert!(fs::read_to_string(&path)
                .unwrap()
                .contains("# private\n[custom]\nname = 'keep'"));
        }
        for bad in [
            "[permissions",
            "permissions = 1",
            "permissions.auto_approve = 'false'",
            "permissions.auto_approv = false",
            "permissions.level = 'bogus'",
            "permissions.sessions.0123456789abcdef0123456789abcdef = true",
            "permissions.sessions.not_an_id = 'manual'",
            "permissions.level='full'\npermissions.auto_approve=false",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(read(&path, id).is_err(), "accepted {bad}");
            assert!(save_at(&path, None, Some(Level::Full)).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
    }
}
