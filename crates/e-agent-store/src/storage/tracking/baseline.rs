use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Weak},
};

use super::{command::Targets, path_key, Snapshot};

// The observation owns the ticket. Abandoned calls stop competing even if
// the native worker disappears without sending a result.
#[derive(Default)]
pub(super) struct Windows(Vec<Window>);

pub(super) struct Window {
    ticket: Weak<()>,
    project: String,
    registrations: Option<HashSet<String>>,
    overlapping: bool,
}

impl Windows {
    pub fn begin(&mut self, mut window: Window) {
        self.0.retain(|entry| entry.ticket.strong_count() > 0);
        for active in self
            .0
            .iter_mut()
            .filter(|entry| entry.project == window.project)
        {
            active.overlapping = true;
            window.overlapping = true;
        }
        self.0.push(window);
    }

    pub fn finish(&mut self, ticket: &Arc<()>) -> Option<Window> {
        let key = Arc::downgrade(ticket);
        let index = self.0.iter().position(|entry| entry.ticket.ptr_eq(&key))?;
        Some(self.0.swap_remove(index))
    }
}

fn registrations(admin: &Path) -> std::io::Result<HashSet<String>> {
    let entries = match std::fs::read_dir(admin) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(e) => return Err(e),
    };
    entries
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

impl Window {
    pub fn capture(ticket: Weak<()>, common: &Path, needs_baseline: bool) -> Self {
        Self {
            ticket,
            project: path_key(common),
            registrations: if needs_baseline {
                registrations(&common.join("worktrees")).ok()
            } else {
                None
            },
            overlapping: false,
        }
    }

    pub fn additions(self, snapshot: &Snapshot, targets: Targets) -> Vec<(String, bool)> {
        let Some(before) = self.registrations else {
            return Vec::new();
        };
        if snapshot.project != self.project {
            return Vec::new();
        }
        let paths: HashSet<_> = targets.paths.iter().map(|p| path_key(p)).collect();
        let added: Vec<_> = snapshot
            .linked
            .iter()
            .filter(|(id, _)| !before.contains(*id))
            .collect();
        let unique_dynamic = targets.dynamic && !self.overlapping && added.len() == 1;
        added
            .into_iter()
            .filter_map(|(id, path)| {
                let exact = paths.contains(path);
                (exact || unique_dynamic).then(|| (id.clone(), exact && !self.overlapping))
            })
            .collect()
    }
}
