#[cfg(test)]
mod tests;

use anyhow::{Context, Result};
use e_runtime::project_memory::Preference;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use toml_edit::{value, DocumentMut};

pub(super) struct Policy {
    path: Option<PathBuf>,
    default: bool,
    revision: AtomicU64,
    edits: Mutex<()>,
}

fn read(path: &Path, default: bool) -> Result<(DocumentMut, bool)> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => String::new(),
        Err(_) => anyhow::bail!("Cannot read project memory settings"),
    };
    let doc = text
        .parse::<DocumentMut>()
        .map_err(|_| anyhow::anyhow!("Invalid config.toml"))?;
    let enabled = doc.get("project_memory").map_or(Ok(default), |v| {
        v.as_bool().context("project_memory must be a Boolean")
    })?;
    Ok((doc, enabled))
}

impl Policy {
    pub(super) fn new(path: Option<PathBuf>, default: bool) -> Arc<Self> {
        let enabled = path
            .as_deref()
            .is_some_and(|p| read(p, default).is_ok_and(|(_, enabled)| enabled));
        Arc::new(Self {
            path,
            default,
            revision: AtomicU64::new(u64::from(enabled)),
            edits: Mutex::new(()),
        })
    }

    pub(super) fn authorization(&self) -> Option<u64> {
        let revision = self.revision.load(Ordering::Acquire);
        (revision % 2 == 1).then_some(revision)
    }

    fn publish(&self, enabled: bool) {
        if self.authorization().is_some() != enabled {
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
    }

    pub(super) async fn request(self: Arc<Self>, request: Preference) -> Result<bool> {
        tokio::task::spawn_blocking(move || {
            let _serial = self.edits.lock().unwrap();
            let Some(path) = self.path.as_deref() else {
                anyhow::bail!("No user configuration directory");
            };
            match request {
                Preference::Read => {
                    let result = read(path, self.default).map(|(_, enabled)| enabled);
                    self.publish(result.as_ref().is_ok_and(|enabled| *enabled));
                    result
                }
                Preference::Save { enabled } | Preference::FinishSetup { enabled, .. } => {
                    let edit = crate::storage::ConfigEdit::begin(path)
                        .context("Cannot lock project memory settings")?;
                    let (mut doc, _) = read(path, self.default)?;
                    if let Preference::FinishSetup { agents, .. } = request {
                        if !agents.is_empty() {
                            anyhow::ensure!(
                                agents.len() <= e_runtime::BackendId::ALL.len(),
                                "Too many agent setting edits"
                            );
                            let mut config =
                                toml::from_str::<e_runtime::AgentSettings>(&doc.to_string())
                                    .context("Invalid agent settings")?;
                            for (id, enabled) in agents {
                                config.agents.set(id, enabled);
                            }
                            let disabled: toml_edit::Array = config
                                .agents
                                .disabled_names()
                                .iter()
                                .map(String::as_str)
                                .collect();
                            if !doc.contains_key("agents") {
                                doc["agents"] = toml_edit::Item::Table(toml_edit::Table::new());
                            }
                            doc["agents"]
                                .as_table_like_mut()
                                .context("Invalid agents table")?
                                .insert("disabled", value(disabled));
                        }
                    }
                    doc["project_memory"] = value(enabled);
                    edit.persist(&doc.to_string())
                        .context("Cannot save project memory settings")?;
                    self.publish(enabled);
                    Ok(enabled)
                }
            }
        })
        .await?
    }
}
