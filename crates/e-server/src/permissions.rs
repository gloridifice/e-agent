//! Service-owned preferences; never consult the execution directory.
use anyhow::{ensure, Context, Result};
use e_runtime::{BackendId, LaunchPolicy, PermissionLevel as Level, Permissions, ToolOperation};
use std::{
    fs,
    path::{Path, PathBuf},
};
mod handlers;
pub(crate) use handlers::*;
use tokio::sync::watch;
use toml_edit::{value, DocumentMut, Item, Table};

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
pub(crate) fn registered(backend: BackendId) -> &'static dyn Handler {
    match backend {
        BackendId::Pi => &Pi,
        BackendId::Codex => &Codex,
        BackendId::Claude => &Claude,
        BackendId::Antigravity => &ANTIGRAVITY,
        BackendId::Cursor => &CURSOR,
        BackendId::Dsh => &Dsh,
    }
}
pub(crate) fn launch(backend: BackendId, id: &str) -> LaunchPolicy {
    registered(backend).launch(id)
}
static CHANGES: std::sync::LazyLock<watch::Sender<()>> =
    std::sync::LazyLock::new(|| watch::channel(()).0);
pub(crate) fn subscribe() -> watch::Receiver<()> {
    CHANGES.subscribe()
}
pub(crate) fn save(session: Option<&str>, level: Option<Level>) -> Result<()> {
    save_at(&path()?, session, level)?;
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
    pub(crate) fn full(&self) -> bool {
        self.0 == Level::Full
    }
    pub(crate) fn allows(&self, operation: Option<&ToolOperation>) -> bool {
        match (self.0, operation) {
            (_, None) | (Level::Manual, _) => false,
            (Level::Full, Some(_)) => true,
            (Level::Automatic, Some(ToolOperation::Command { line, exact: true })) => matches!(
                line.as_str(),
                "pwd" | "whoami" | "hostname" | "Get-Location" | "/bin/pwd" | "/usr/bin/whoami"
            ),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permission_broker_requires_operation_and_exact_inspection_evidence() {
        for (line, exact, automatic) in [
            ("pwd", true, true),
            ("pwd", false, false),
            ("pwd && echo more", true, false),
            ("whoami > file", true, false),
            ("Get-ChildItem -Path .", false, false),
        ] {
            let op = ANTIGRAVITY.operation(AcpCall {
                kind: Some("execute"),
                command: Some(line),
                exact,
                mcp: false,
            });
            assert_eq!(
                Broker(Level::Automatic).allows(op.as_ref()),
                automatic,
                "{line}"
            );
            assert!(Broker(Level::Full).allows(op.as_ref()));
            assert!(!Broker(Level::Manual).allows(op.as_ref()));
        }
        for (title, message) in [
            ("Continue?", "Bash: pwd"),
            ("Permission required", "Sign in"),
            ("Allow command?", "Always allow this tool?"),
            ("Tool permission", "Write: "),
        ] {
            assert!(
                !Broker(Level::Full).allows(Pi.operation(Confirmation { title, message }).as_ref())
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
    fn permission_edits_are_locked_preserving_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(read(&path, "a").unwrap().1.effective(), Level::Full);
        for (old, expected) in [(true, Level::Automatic), (false, Level::Manual)] {
            fs::write(
                &path,
                format!(
                    "# private\n[custom]\nname = 'keep'\n[permissions]\nauto_approve = {old}\n"
                ),
            )
            .unwrap();
            save_at(&path, Some("a"), Some(Level::Full)).unwrap();
            assert_eq!(read(&path, "b").unwrap().1.effective(), expected);
            save_at(&path, None, Some(Level::Manual)).unwrap();
            assert_eq!(read(&path, "a").unwrap().1.effective(), Level::Full);
            save_at(&path, Some("a"), None).unwrap();
            assert_eq!(read(&path, "a").unwrap().1.effective(), Level::Manual);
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
            "permissions.sessions.a = true",
            "permissions.level='full'\npermissions.auto_approve=false",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(read(&path, "a").is_err());
            assert!(save_at(&path, None, Some(Level::Full)).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
    }
}
