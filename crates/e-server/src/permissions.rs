//! User policy for E-managed native workers. Never consult the execution directory.
use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use e_runtime::{BackendId, LaunchPolicy};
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

fn read(path: &Path) -> Result<(DocumentMut, bool)> {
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
    let enabled = match doc.get("permissions") {
        None => true,
        Some(item) => {
            let table = item
                .as_table_like()
                .context("Invalid [permissions] table")?;
            match table.get("auto_approve") {
                Some(item) => item
                    .as_bool()
                    .context("permissions.auto_approve must be boolean")?,
                None => {
                    ensure!(table.is_empty(), "Unrecognized [permissions] settings");
                    true
                }
            }
        }
    };
    Ok((doc, enabled))
}

pub(crate) fn preference() -> Result<bool> {
    read(&path()?).map(|(_, enabled)| enabled)
}

pub(crate) fn enabled() -> bool {
    preference().unwrap_or(false)
}

pub(crate) fn launch(backend: BackendId) -> LaunchPolicy {
    match (backend, enabled()) {
        (
            BackendId::Codex | BackendId::Antigravity | BackendId::Claude | BackendId::Cursor,
            auto_approve,
        ) => LaunchPolicy::Managed { auto_approve },
        (BackendId::Dsh, true) => LaunchPolicy::FullAccess,
        _ => LaunchPolicy::NativeDefault,
    }
}

pub(crate) fn save(enabled: bool) -> Result<()> {
    save_at(&path()?, enabled)
}

fn save_at(path: &Path, enabled: bool) -> Result<()> {
    let edit = crate::storage::ConfigEdit::begin(path)?;
    let (mut doc, _) = read(path)?;
    doc.entry("permissions")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .context("Invalid permissions")?
        .insert("auto_approve", value(enabled));
    edit.persist(&doc.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_edits_are_locked_preserving_and_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert!(read(&path).unwrap().1);
        fs::write(&path, "# private\n[custom]\nname = 'keep'\n").unwrap();
        save_at(&path, false).unwrap();
        let lock = crate::storage::ConfigEdit::begin(&path).unwrap();
        assert!(save_at(&path, true).is_err());
        drop(lock);
        assert!(!read(&path).unwrap().1);
        assert!(fs::read_to_string(&path)
            .unwrap()
            .contains("# private\n[custom]\nname = 'keep'"));
        save_at(&path, true).unwrap();
        assert!(read(&path).unwrap().1);
        for bad in [
            "[permissions",
            "permissions = 1",
            "permissions.auto_approve = 'false'",
            "permissions.auto_approv = false",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(read(&path).is_err());
            assert!(save_at(&path, true).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
    }
}
