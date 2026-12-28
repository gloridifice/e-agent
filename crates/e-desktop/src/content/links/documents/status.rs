use super::*;
use std::collections::HashSet;

fn collect_documents(root: &Path, replies: Vec<String>, older: Vec<Document>) -> Vec<Document> {
    let mut documents = Vec::new();
    for body in replies {
        visit_files(&body, root, |_, doc| documents.push(doc));
    }
    documents.extend(older);
    let mut paths = HashSet::new();
    documents.retain(|doc| paths.insert(doc.file.path.clone()));
    documents
}

#[derive(Default)]
pub(crate) struct StatusFiles {
    dirty: bool,
    root: PathBuf,
    sources: Vec<Source>,
    pub(crate) documents: Vec<Document>,
    task: Option<Task<()>>,
}

impl StatusFiles {
    pub(crate) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(crate) fn refresh(
        &mut self,
        key: Key,
        root: &Path,
        items: &[Item],
        index: &Index,
        cx: &mut Context<Desktop>,
    ) {
        if !std::mem::take(&mut self.dirty) && self.root == root {
            return;
        }
        // Virtualized chat rows may never have been mounted. Use the same delivery rules
        // on completed replies, independently of the scroll position and hover state.
        let replies: Vec<_> = items
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(i, item)| {
                let Item::Answer(answer) = item else {
                    return None;
                };
                (!answer.unfinished
                    && answer.text.contains("attachment")
                    && answer.text.contains("]("))
                .then(|| (index.source(i), &answer.text))
            })
            .collect();
        let sources: Vec<_> = replies.iter().map(|r| r.0).collect();
        if self.root == root && self.sources == sources {
            return;
        }
        // A newly completed reply usually extends the same history. Reuse already
        // resolved deliveries only if all of their source revisions still match.
        let count = if self.root == root && self.task.is_none() && sources.ends_with(&self.sources)
        {
            replies.len() - self.sources.len()
        } else {
            self.documents.clear();
            replies.len()
        };
        self.task = None;
        self.root = root.to_owned();
        self.sources.clone_from(&sources);
        if replies.is_empty() {
            return;
        }
        let bodies = replies
            .into_iter()
            .take(count)
            .map(|(_, text)| text.clone())
            .collect();
        let older = self.documents.clone();
        let root = self.root.clone();
        self.task = Some(cx.spawn(async move |desktop, cx| {
            let documents = cx
                .background_spawn(async move { collect_documents(&root, bodies, older) })
                .await;
            let _ = desktop.update(cx, |s, cx| {
                let Some(chat) = s.chats.get_mut(&key) else {
                    return;
                };
                let Some(status) = &mut chat.panels.status else {
                    return;
                };
                if chat.remote.is_none()
                    && status.files.root == chat.session.info.cwd
                    && status.files.sources == sources
                    && sources
                        .iter()
                        .all(|source| chat.transcript.index.current(*source).is_some())
                {
                    status.files.task = None;
                    status.files.documents = documents;
                    cx.notify();
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::collect_documents;
    use std::fs;

    #[test]
    fn workspace_bot_lists_real_deliveries_once_and_rechecks_on_reveal() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        fs::write(root.join("报告.md"), "report").unwrap();
        fs::write(root.join("new.bin"), "data").unwrap();
        let first = r#"[report](报告.md "attachment")"#;
        let older = collect_documents(root, vec![first.into()], vec![]);
        assert_eq!(older.len(), 1);
        let reply = r#"[new](new.bin "attachment")

[again](./报告.md "attachment")

[missing](absent.md "attachment")

[ordinary](报告.md)"#;
        let docs = collect_documents(root, vec![reply.into()], older);
        assert_eq!(docs.len(), 2);
        assert!(docs[0].file.path.ends_with("new.bin"));
        assert!(docs[1].recheck().unwrap().ends_with("报告.md"));
        fs::remove_file(root.join("报告.md")).unwrap();
        assert!(docs[1].recheck().is_none());
    }
}
