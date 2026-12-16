use super::*;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Branches {
    paths: Vec<PathBuf>,
    values: HashMap<PathBuf, Branch>,
    refresh: Option<Task<()>>,
}

#[derive(PartialEq)]
struct Branch {
    name: String,
    behind: u64,
    ahead: u64,
}

fn git(path: &Path, args: &[&str]) -> Option<String> {
    let mut command = e_runtime::background_process::command("git");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_NAMESPACE",
    ] {
        command.env_remove(key);
    }
    let output = command
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

impl Branch {
    fn read(path: &Path) -> Option<Self> {
        let name = git(path, &["branch", "--show-current"]).filter(|s| !s.is_empty())?;
        let (behind, ahead) = git(
            path,
            &["rev-list", "--left-right", "--count", "@{upstream}...HEAD"],
        )
        .and_then(|s| {
            let mut counts = s.split_whitespace();
            Some((counts.next()?.parse().ok()?, counts.next()?.parse().ok()?))
        })
        .unwrap_or_default();
        Some(Self {
            name,
            behind,
            ahead,
        })
    }
}

impl Branches {
    pub(crate) fn invalidate(&mut self) {
        self.refresh = None;
    }

    pub(super) fn watch(&mut self, paths: Vec<PathBuf>, w: &Window, cx: &mut Cx) {
        if paths.is_empty() {
            self.invalidate();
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
                        .spawn(async move { Branch::read(&dir) })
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

    pub(super) fn label(&self, path: &Path, over: f32, cx: &App) -> Div {
        let colors = crate::theme::colors(cx);
        // Match the smaller label's baseline to the 13 px project title.
        let mut label = row()
            .relative()
            .top(px(1.))
            .min_w(px(48.))
            .max_w(relative(0.55))
            .justify_end()
            .gap(px(4.))
            .opacity(1. - over)
            .text_size(super::type_size(11.))
            .text_color(rgb(colors.text_muted));
        if let Some(branch) = self.values.get(path) {
            label = label.child(div().min_w_0().truncate().child(branch.name.clone()));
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
