use super::*;
use e_client::directory::WorkspaceKey;
use e_runtime::host_catalog::Branch;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Branches {
    paths: Vec<PathBuf>,
    values: HashMap<PathBuf, Branch>,
    refresh: Option<Task<()>>,
    remote: HashMap<WorkspaceKey, RemoteWatch>,
}

struct RemoteWatch {
    value: Option<crate::port::RemoteBranch>,
    _task: Task<()>,
}

fn git(path: &Path, args: &[&str]) -> Option<String> {
    let output = Branch::command(path).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn read(path: &Path) -> Option<Branch> {
    let name = git(path, Branch::NAME).filter(|s| !s.is_empty())?;
    let counts = git(path, Branch::DIVERGENCE);
    let dirty = Branch::command(path)
        .args(Branch::DIRTY)
        .output()
        .is_ok_and(|out| out.status.code() == Some(1));
    Some(Branch::from_status(name, dirty, counts.as_deref()))
}

impl Branches {
    pub(super) fn local_name(&self, path: &Path) -> Option<&str> {
        self.values.get(path).map(|branch| branch.name.as_str())
    }

    pub(crate) fn invalidate(&mut self) {
        self.refresh = None;
        self.remote.clear();
    }

    pub(crate) fn retain_remote(&mut self, online: &std::collections::HashSet<WorkspaceKey>) {
        self.remote.retain(|ws, _| online.contains(ws));
    }

    pub(super) fn watch_remote(
        &mut self,
        visible: Vec<WorkspaceKey>,
        commands: &crate::port::Commands,
        w: &Window,
        cx: &mut Cx,
    ) {
        self.remote.retain(|ws, _| visible.contains(ws));
        for ws in visible {
            self.remote.entry(ws.clone()).or_insert_with(|| {
                let commands = commands.clone();
                let task = cx.spawn_in(w, async move |view, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                    loop {
                        let (reply, response) = tokio::sync::oneshot::channel();
                        let _ = commands.try_send(Command::RemoteBranch(ws.clone(), reply));
                        let value = response.await.ok();
                        if view
                            .update(cx, |s, cx| {
                                if let Some(watch) = s.branches.remote.get_mut(&ws) {
                                    watch.value = value;
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_secs(15))
                            .await;
                        if !view
                            .update_in(cx, |_, w, _| w.is_window_active())
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                });
                RemoteWatch {
                    value: None,
                    _task: task,
                }
            });
        }
    }

    pub(super) fn watch(&mut self, paths: Vec<PathBuf>, w: &Window, cx: &mut Cx) {
        if paths.is_empty() {
            self.refresh = None;
            return;
        }
        if self.refresh.is_some() && self.paths == paths {
            return;
        }
        self.paths.clone_from(&paths);
        self.refresh = Some(cx.spawn_in(w, async move |view, cx| {
            // Don't launch Git for headers that only pass through during a scroll.
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            loop {
                let mut values = HashMap::new();
                for path in &paths {
                    let dir = path.clone();
                    if let Some(branch) = cx
                        .background_executor()
                        .spawn(async move { read(&dir) })
                        .await
                    {
                        values.insert(path.clone(), branch);
                    }
                }
                if view
                    .update(cx, |s, cx| {
                        if s.branches.values != values {
                            s.branches.values = values;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(15))
                    .await;
                if !view
                    .update_in(cx, |_, w, _| w.is_window_active())
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
    }

    pub(super) fn label(&self, project: &ProjectKey, over: f32, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        // Match the smaller label's baseline to the 13 px project title.
        let mut label = row()
            .relative()
            .top(px(1.))
            .min_w(px(90.))
            .max_w(relative(0.55))
            .justify_end()
            .gap(px(4.))
            .opacity(1. - over)
            .text_size(super::type_size(11.))
            .text_color(rgb(colors.text_muted));
        let branch = match project {
            ProjectKey::Local(path) => self.values.get(path),
            ProjectKey::Remote(ws) => self
                .remote
                .get(ws)
                .and_then(|watch| watch.value.as_ref())
                .filter(|value| {
                    value
                        .mount
                        .as_ref()
                        .is_none_or(|mount| mount.live() && mount.key() == ws)
                })
                .map(|value| &value.status),
        };
        if let Some(branch) = branch {
            let mut name = row()
                .min_w_0()
                .child(div().min_w_0().truncate().child(branch.name.clone()));
            if branch.dirty {
                name = name.child(div().flex_shrink_0().child("*"));
            }
            label = label.child(name);
            for (count, icon, color) in [
                (branch.behind, Glyph::ArrowDown, colors.error),
                (branch.ahead, Glyph::ArrowUp, colors.success),
            ] {
                if count > 0 {
                    label = label.child(
                        row()
                            .flex_shrink_0()
                            .text_color(rgb(color))
                            .child(glyph(icon, 12.))
                            .child(count.to_string()),
                    );
                }
            }
        }
        label
    }
}
