use super::*;
use e_runtime::bot::{Profile, Request, Snapshot};
use std::path::Path;

fn project_root(path: &Path) -> PathBuf {
    let main = e_runtime::host_catalog::Branch::command(path)
        .args(["worktree", "list", "--porcelain", "-z"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            let first = o.stdout.split(|&b| b == 0).next()?;
            Some(PathBuf::from(
                std::str::from_utf8(first).ok()?.strip_prefix("worktree ")?,
            ))
        });
    main.unwrap_or_else(|| path.canonicalize().unwrap_or_else(|_| path.to_owned()))
}

impl Desktop {
    pub(crate) fn sync_assignment_input(&mut self, cx: &mut Context<Self>) {
        if self.demo {
            return;
        }
        for (&key, chat) in &mut self.chats {
            if chat.remote.is_some() || !chat.session.controller || !chat.session.connected {
                continue;
            }
            let composer = &mut chat.composer;
            let Some((signal, last)) = &mut chat.session.assignment_input else {
                continue;
            };
            if signal.is_closed() || composer.editor.is_none() {
                continue;
            }
            let editing = composer.has_draft(cx)
                || composer.queue_edit.is_some()
                || composer.pending.is_some()
                || composer.delivery_warning.is_some()
                || !composer.attachments.imports.is_empty()
                || self.voice.active(key)
                || self.composer_activity.is_composing(key);
            let pending = editing || composer.checkpoint.get() != Checkpoint::Empty;
            // Report even an empty composer once per generation before allowing takeover.
            if last.replace(pending) != Some(pending) {
                signal.send_replace(pending);
            }
            if editing
                || composer.checkpoint.get() != Checkpoint::Stored
                || self
                    .bots
                    .profiles
                    .iter()
                    .any(|p| p.id == chat.session.info.id)
            {
                continue;
            }
            let id = chat.session.info.id.clone();
            let reply = self.drafts.as_ref().and_then(|drafts| drafts.clear(&id));
            composer.checkpoint.set(Checkpoint::Clearing);
            composer.clear_generation += 1;
            let generation = composer.clear_generation;
            // The worker only acknowledges disk state. A fresh render checks the current
            // controller and editor again; never publish through a captured grant.
            cx.spawn(async move |view, cx| {
                let cleared = match reply {
                    Some(reply) => matches!(reply.await, Ok(true)),
                    None => false,
                };
                let _ = view.update(cx, |s, cx| {
                    let Some(chat) = s.chats.get_mut(&key) else {
                        return;
                    };
                    let composer = &chat.composer;
                    if chat.session.info.id != id
                        || composer.clear_generation != generation
                        || composer.checkpoint.get() != Checkpoint::Clearing
                    {
                        return;
                    }
                    if cleared {
                        composer.checkpoint.set(Checkpoint::Empty);
                    } else {
                        composer.checkpoint.set(Checkpoint::Protected);
                        s.report(Notification::new(
                            Source::Local,
                            Kind::Draft,
                            Level::Error,
                            Some(key),
                            tr(
                                "无法清除私有草稿，原文件已保留。",
                                "Cannot clear private draft. Original file kept.",
                            ),
                        ));
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn resolve_bot_projects(&mut self, cx: &mut Context<Self>) {
        if self.bots.profiles.is_empty() || !self.loaded || self.bot_ui.resolving {
            return;
        }
        let paths: Vec<_> = self
            .projects
            .iter()
            .filter(|p| !self.bot_ui.roots.contains_key(*p))
            .cloned()
            .collect();
        if self.demo || paths.is_empty() {
            for bot in &self.bots.profiles {
                if !self
                    .projects
                    .iter()
                    .any(|path| path == &bot.root || self.bot_ui.roots.get(path) == Some(&bot.root))
                {
                    self.projects.push(bot.root.clone());
                }
            }
            return;
        }
        self.bot_ui.resolving = true;
        cx.spawn(async move |view, cx| {
            for path in paths {
                let dir = path.clone();
                let root = cx
                    .background_executor()
                    .spawn(async move { project_root(&dir) })
                    .await;
                if view
                    .update(cx, |s, cx| {
                        if s.projects.contains(&path) {
                            s.bot_ui.roots.entry(path).or_insert(root);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = view.update(cx, |s, cx| {
                s.bot_ui.resolving = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn project_bot(&self, path: &Path) -> Option<&Profile> {
        let root = self.bot_ui.roots.get(path).map_or(path, PathBuf::as_path);
        self.bots
            .profiles
            .iter()
            .find(|p| p.root == root || p.root == path)
    }

    pub(crate) fn bot_group(&self, bot: &Profile) -> Option<&PathBuf> {
        self.projects.iter().find(|path| {
            !self.hidden_projects.contains_key(*path)
                && self.project_bot(path).is_some_and(|p| p.id == bot.id)
        })
    }

    pub(crate) fn local_session(&self, id: &str) -> Option<Key> {
        self.chats
            .iter()
            .find_map(|(&key, c)| (c.remote.is_none() && c.session.info.id == id).then_some(key))
    }

    pub(super) fn include_bots(&self, rows: &mut Vec<Session>) {
        // The ordinary picker can omit coordinator history, including a never-sent Bot.
        for bot in &self.bots.profiles {
            if !rows.iter().any(|r| r.id == bot.id) && self.local_session(&bot.id).is_none() {
                rows.push(Session {
                    id: bot.id.clone(),
                    cwd: bot.root.clone(),
                    title: bot.name.clone(),
                    temporary: false,
                    bot_created_ms: None,
                    worktree_count: 0,
                    route: self.models.first().cloned().unwrap_or(Route {
                        backend: e_runtime::BackendId::Pi,
                        model: None,
                    }),
                });
            }
        }
    }

    pub(crate) fn request_bot(&mut self, request: Request) {
        if self.bot_ui.pending.is_some() {
            self.local_error(tr(
                "请等待 Bot 操作完成",
                "Wait for the current Bot operation.",
            ));
        } else if self.dispatch(Command::Bot(request)) {
            self.bot_ui.pending = Some(self.current);
        }
    }

    pub(super) fn receive_bots(
        &mut self,
        request: Request,
        result: Result<Snapshot, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = if matches!(request, Request::List) {
            None
        } else {
            self.bot_ui.pending.take()
        };
        let mut snapshot = match result {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.local_error(format!("Bot: {error}"));
                return;
            }
        };
        let created =
            std::mem::take(&mut snapshot.created) && matches!(request, Request::Create { .. });
        let selected = snapshot.selected.take();
        let facts = std::mem::take(&mut snapshot.facts);
        let changed = snapshot.profiles != self.bots.profiles;
        let previous = std::mem::replace(&mut self.bots, std::rc::Rc::new(snapshot));
        if !self.loaded {
            return;
        }
        if changed {
            self.list(Vec::new(), w, cx);
            for chat in self.chats.values_mut().filter(|chat| chat.remote.is_none()) {
                let id = &chat.session.info.id;
                let bot = self.bots.profiles.iter().any(|p| p.id == *id);
                chat.panels.set_bot(bot, &mut chat.preview.prefs);
                if bot != previous.profiles.iter().any(|p| p.id == *id)
                    && !chat.transcript.items.is_empty()
                {
                    chat.update_rows(
                        0,
                        chat.anchor(),
                        false,
                        w.viewport_size().height,
                        self.compact_tool_calls,
                        bot,
                    );
                }
            }
            let hidden: HashSet<_> = self
                .chats
                .keys()
                .copied()
                .filter(|&k| self.bot_profile(k).is_some_and(|p| p.hidden))
                .collect();
            for &key in &hidden {
                let chat = &self.chats[&key];
                let id = &chat.session.info.id;
                if let Some(drafts) = &self.drafts
                    && !previous.profiles.iter().any(|p| p.hidden && p.id == *id)
                {
                    chat.composer
                        .checkpoint(drafts, id, self.voice_at_exit(key), cx);
                }
                if self.is_open_chat(key) {
                    self.remove_chat_tab(key, true, w, cx);
                }
            }
            self.position = self
                .history
                .iter()
                .take(self.position)
                .filter(|k| !hidden.contains(k))
                .count();
            self.history.retain(|k| !hidden.contains(k));
            self.position = self.position.min(self.history.len().saturating_sub(1));
        }
        self.update_bot_sheet(&request, selected.as_deref(), facts, w, cx);
        if !matches!(
            request,
            Request::Create { .. } | Request::Visibility { hidden: false, .. }
        ) {
            return;
        }
        let Some(profile) = self
            .bots
            .profiles
            .iter()
            .find(|p| Some(&p.id) == selected.as_ref())
        else {
            return;
        };
        if let Request::Create { cwd } = request {
            self.bot_ui.roots.insert(cwd, profile.root.clone());
        }
        if profile.hidden {
            self.local_error(tr(
                "Bot 已隐藏，请从项目菜单恢复",
                "This Bot is hidden. Show it from the project menu.",
            ));
            return;
        }
        if let Some(group) = self.bot_group(profile).cloned() {
            self.collapsed.remove(&group);
            if origin == Some(self.current)
                && self.menu.is_none()
                && self.context_menu.is_none()
                && let Some(k) = self.local_session(&profile.id)
            {
                self.activate(k, None, w, cx);
                if created && self.current == k {
                    self.offer_bot_routes(k, w, cx);
                }
            }
        }
    }
}
