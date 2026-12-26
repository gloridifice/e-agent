use crate::{attachments, i18n::tr, port::MAX_OPEN_SESSIONS};
use anyhow::{Context, Result, ensure};
use async_channel::{Receiver, Sender, bounded};
use e_agent_store::offline::{ConversationId, MAX_SAVED_COMPOSER_BYTES, ensure_private_directory};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};
use yummy_gpui::kit::component::input::{InlineToken, InputContent};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    text: String,
    tokens: Vec<(Range<usize>, String, String)>,
    files: BTreeMap<u64, PathBuf>,
}

pub struct Restored {
    pub content: InputContent,
    pub files: BTreeMap<u64, Arc<attachments::File>>,
    pub missing: bool,
}

impl Draft {
    pub fn capture(content: InputContent, attachments: &attachments::Draft) -> Self {
        let files = attachments
            .files
            .iter()
            .filter_map(|(&id, file)| {
                let file = file.as_ref()?;
                checkpointable_file(file).then(|| (id, file.path.clone()))
            })
            .collect();
        let tokens = content
            .tokens()
            .iter()
            .filter_map(|span| {
                let token = span.token();
                (token.id().starts_with("file:")
                    || token.id().starts_with("attachment:")
                    || crate::ui::citations::token_quote(token).is_some())
                .then(|| {
                    (
                        span.range(),
                        token.id().to_string(),
                        token.label().to_string(),
                    )
                })
            })
            .collect();
        Self {
            text: content.text().to_string(),
            tokens,
            files,
        }
    }

    pub(crate) fn append_dictation(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn restore(self) -> Result<Restored> {
        ensure!(
            self.files.len() <= attachments::LIMIT,
            "Too many draft attachments"
        );
        let mut files = BTreeMap::new();
        let mut missing = false;
        for (id, path) in self.files {
            ensure!((1..u64::MAX).contains(&id), "Invalid draft attachment");
            if local_file(&path)
                && let Ok(file) = attachments::File::inspect(path, None)
                && !file.image
            {
                files.insert(id, file);
            } else {
                missing = true;
            }
        }
        let mut text = String::with_capacity(self.text.len());
        let mut spans = Vec::new();
        let mut end = 0;
        for (range, id, label) in self.tokens {
            text.push_str(
                self.text
                    .get(end..range.start)
                    .context("Invalid draft ordering")?,
            );
            let value = self
                .text
                .get(range.clone())
                .context("Invalid draft range")?;
            end = range.end;
            if let Some(number) = id.strip_prefix("attachment:") {
                let number = number.parse::<u64>()?;
                ensure!(value == format!("[#{number}]"), "Invalid attachment label");
                if !files.contains_key(&number) {
                    missing = true;
                    continue;
                }
            }
            let start = text.len();
            text.push_str(value);
            let token = InlineToken::new(id, value.to_owned()).with_label(label);
            ensure!(
                token.id().starts_with("attachment:")
                    || (token.id().starts_with("file:") && value.starts_with('@'))
                    || crate::ui::citations::token_quote(&token).is_some(),
                "Invalid draft reference"
            );
            spans.push((start..text.len(), token));
        }
        text.push_str(&self.text[end..]);
        let mut content = InputContent::new(text);
        for (range, token) in spans {
            content = content
                .with_token(range, token)
                .map_err(|_| anyhow::anyhow!("Invalid draft token"))?;
        }
        Ok(Restored {
            content,
            files,
            missing,
        })
    }
}

pub(crate) fn checkpointable_file(file: &attachments::File) -> bool {
    !file.image && file.lines.is_none() && local_file(&file.path)
}

fn local_file(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
            && path.is_absolute()
    }
    #[cfg(not(windows))]
    path.is_absolute()
}

struct Store {
    directory: PathBuf,
    _lease: File,
    known: HashMap<ConversationId, [u8; 32]>,
}

fn regular(path: &Path) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(meta.is_file(), "Unsafe desktop checkpoint");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                == 0,
            "Unsafe desktop checkpoint"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.mode() & 0o077 == 0 && meta.nlink() == 1,
            "Unsafe desktop checkpoint"
        );
    }
    Ok(true)
}

impl Store {
    fn open(root: &Path, identity: &str) -> Result<Self> {
        ensure!(
            (1..=64).contains(&identity.len())
                && identity
                    .bytes()
                    .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-')),
            "Invalid EAGENT_DRAFT_CLIENT"
        );
        let parent = root.join("private-drafts");
        ensure_private_directory(&parent)?;
        let directory = parent.join(format!("desktop-{identity}"));
        ensure_private_directory(&directory)?;
        let path = directory.join(".lease");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(!regular(&path)?);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lease = options.open(path)?;
        lease
            .try_lock()
            .context("Desktop draft identity is in use")?;
        Ok(Self {
            directory,
            _lease: lease,
            known: HashMap::new(),
        })
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>> {
        let mut bytes = vec![];
        File::open(path)?
            .take(MAX_SAVED_COMPOSER_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_SAVED_COMPOSER_BYTES,
            "Desktop draft exceeds limit"
        );
        Ok(bytes)
    }

    fn load(&mut self, path: &Path, id: &ConversationId) -> Result<Option<Restored>> {
        if !regular(path)? {
            self.known.remove(id);
            return Ok(None);
        }
        let bytes = self.read(path)?;
        let restored = serde_json::from_slice::<Draft>(&bytes)?.restore()?;
        self.known.insert(id.clone(), Sha256::digest(&bytes).into());
        Ok(Some(restored))
    }

    fn save(&mut self, path: &Path, id: &ConversationId, draft: Draft) -> Result<()> {
        let exists = regular(path)?;
        if exists {
            let digest: [u8; 32] = Sha256::digest(self.read(path)?).into();
            ensure!(
                self.known.get(id) == Some(&digest),
                "Desktop checkpoint changed outside this editor"
            );
        }
        if draft.files.is_empty()
            && draft.text.len()
                == draft
                    .tokens
                    .iter()
                    .filter(|(_, id, _)| id.starts_with("attachment:"))
                    .map(|(range, _, _)| range.len())
                    .sum::<usize>()
        {
            if exists {
                fs::remove_file(path)?;
            }
            self.known.remove(id);
            return Ok(());
        }
        let bytes = serde_json::to_vec(&draft)?;
        ensure!(
            bytes.len() <= MAX_SAVED_COMPOSER_BYTES,
            "Desktop draft exceeds limit"
        );
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| e.error)?;
        self.known.insert(id.clone(), Sha256::digest(bytes).into());
        Ok(())
    }
}

enum Job {
    Load(Sender<Result<Option<Restored>>>),
    Save(Draft, Option<tokio::sync::oneshot::Sender<bool>>),
    Flush(tokio::sync::oneshot::Sender<bool>),
}

pub struct Drafts {
    tx: Sender<(ConversationId, Job)>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drafts {
    pub fn start(root: Option<PathBuf>) -> Result<Self> {
        let identity = std::env::var_os("EAGENT_DRAFT_CLIENT").unwrap_or_else(|| "default".into());
        let root = e_agent_store::offline::resolve_state_root(root)?;
        Self::open(
            &root,
            identity.to_str().context("Invalid EAGENT_DRAFT_CLIENT")?,
        )
    }

    fn open(root: &Path, identity: &str) -> Result<Self> {
        let mut store = Store::open(root, identity)?;
        let (tx, rx) = bounded::<(ConversationId, Job)>(MAX_OPEN_SESSIONS * 3);
        let worker = thread::Builder::new()
            .name("desktop-drafts".into())
            .spawn(move || {
                let mut invalid = HashSet::new();
                let mut failed = HashSet::new();
                while let Ok((id, job)) = rx.recv_blocking() {
                    let path = store.directory.join(format!("{}.json", id.as_str()));
                    match job {
                        Job::Load(reply) => {
                            let result = store.load(&path, &id);
                            if result.is_err() {
                                invalid.insert(id);
                            }
                            let _ = reply.try_send(result);
                        }
                        Job::Save(draft, reply) => {
                            let saved = !invalid.contains(&id)
                                && match store.save(&path, &id, draft) {
                                    Ok(()) => {
                                        failed.remove(&id);
                                        true
                                    }
                                    Err(error) => {
                                        failed.insert(id);
                                        eprintln!(
                                            "{}: {error}",
                                            tr("无法保存桌面草稿", "Cannot save desktop draft")
                                        );
                                        false
                                    }
                                };
                            if let Some(reply) = reply {
                                let _ = reply.send(saved);
                            }
                        }
                        Job::Flush(reply) => {
                            let _ = reply.send(!invalid.contains(&id) && !failed.contains(&id));
                        }
                    }
                }
            })?;
        Ok(Self {
            tx,
            worker: Some(worker),
        })
    }

    pub fn load(&self, id: &str) -> Option<Receiver<Result<Option<Restored>>>> {
        let id = ConversationId::parse(id).ok()?;
        let (tx, rx) = bounded(1);
        let _ = self.tx.try_send((id, Job::Load(tx)));
        Some(rx)
    }

    pub(crate) fn flush(&self, id: &str) -> Option<tokio::sync::oneshot::Receiver<bool>> {
        let id = ConversationId::parse(id).ok()?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tx.try_send((id, Job::Flush(tx))).ok()?;
        Some(rx)
    }

    pub(crate) fn clear(&self, id: &str) -> Option<tokio::sync::oneshot::Receiver<bool>> {
        let id = ConversationId::parse(id).ok()?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.tx
            .try_send((id, Job::Save(Draft::default(), Some(tx))))
            .ok()?;
        Some(rx)
    }

    pub fn save(&self, id: &str, draft: Draft) {
        if let Ok(id) = ConversationId::parse(id) {
            let _ = self.tx.send_blocking((id, Job::Save(draft, None)));
        }
    }
}

#[cfg(test)]
mod tests;

impl Drop for Drafts {
    fn drop(&mut self) {
        self.tx.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
