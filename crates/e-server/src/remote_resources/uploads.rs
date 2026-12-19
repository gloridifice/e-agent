use super::*;
use crate::storage::MAX_TEXT_BYTES;
use e_runtime::remote_resources::{Upload, UploadKind, MAX_UPLOADS};
use std::time::Duration;
use tempfile::TempPath;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::SemaphorePermit,
    time::timeout,
};

static RECEIVERS: Semaphore = Semaphore::const_new(4);
static PENDING: Semaphore = Semaphore::const_new(MAX_UPLOADS * 4);

/// Non-serializable capability. Keep only in the submitting link/request; dropping
/// it (including on cancellation or rejection) unlinks the private temporary file.
pub struct StagedUpload {
    owner: Arc<Owner>,
    upload: Upload,
    path: TempPath,
    _slot: SemaphorePermit<'static>,
}

/// Move into the actor with the request, not into a task waiting for its reply.
pub struct PendingSubmission {
    message: String,
    body_len: usize,
    uploads: Vec<StagedUpload>,
}

impl PendingSubmission {
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The last fallible step of admission, before enqueueing or acknowledging the message.
    pub async fn accept(mut self) -> Result<String> {
        blocking(move || {
            let owner = self.uploads[0].owner.clone();
            let mut index = owner.index.lock().unwrap();
            let mut next = index.clone();
            for file in &self.uploads {
                let name = file
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .context("missing file")?;
                ensure!(next.accepted.insert(name.to_owned()), "duplicate upload");
            }
            owner.commit_prompt(&mut index, next, &self.message, self.body_len)?;
            for file in &mut self.uploads {
                file.path.disable_cleanup(true);
            }
            Ok(self.message)
        })
        .await
    }
}

impl Owner {
    fn commit_prompt(
        &self,
        index: &mut Index,
        mut next: Index,
        message: &str,
        body_len: usize,
    ) -> Result<()> {
        let key = hex(&hash(message.as_bytes()));
        ensure!(
            next.prompt_bodies
                .insert(key.clone(), body_len)
                .is_none_or(|n| n == body_len),
            "conflicting prompt boundary"
        );
        next.persist(&self.private)?;
        *index = next;
        self.prompt_bodies.write().unwrap().insert(key, body_len);
        Ok(())
    }
}

impl ConversationResources {
    pub(crate) fn body_len(&self, message: &str) -> Option<usize> {
        let key = hex(&hash(message.as_bytes()));
        self.0.prompt_bodies.read().unwrap().get(&key).copied()
    }

    pub(crate) async fn remember_prompt(&self, message: &str, body_len: usize) -> Result<()> {
        if let Some(saved) = self.body_len(message) {
            ensure!(saved == body_len, "conflicting prompt boundary");
            return Ok(());
        }
        let owner = self.0.clone();
        let message = message.to_owned();
        blocking(move || {
            let mut index = owner.index.lock().unwrap();
            let next = index.clone();
            owner.commit_prompt(&mut index, next, &message, body_len)
        })
        .await
    }

    /// A dedicated, finite stream per attachment. Require FIN, not just a matching prefix.
    pub async fn stage(
        &self,
        upload: Upload,
        stream: impl AsyncRead + Unpin,
    ) -> Result<StagedUpload> {
        ensure!(upload.length <= MAX_RESOURCE_BYTES, "attachment too large");
        let slot = PENDING.try_acquire().context("too many pending uploads")?;
        let _receiver = RECEIVERS.try_acquire().context("upload receivers busy")?;
        let mut bytes = Vec::with_capacity(upload.length as usize + 1);
        timeout(
            Duration::from_secs(30),
            stream.take(upload.length + 1).read_to_end(&mut bytes),
        )
        .await??;
        ensure!(bytes.len() as u64 == upload.length, "wrong upload length");
        let owner = self.0.clone();
        blocking(move || {
            ensure!(hash(&bytes) == upload.sha256, "wrong upload digest");
            let suffix = match upload.kind {
                UploadKind::File => ".bin",
                UploadKind::Text => {
                    std::str::from_utf8(&bytes)?;
                    ".txt"
                }
                UploadKind::Image => {
                    decode(&bytes, None)?;
                    match image::guess_format(&bytes)? {
                        ImageFormat::Png => ".png",
                        ImageFormat::Jpeg => ".jpg",
                        ImageFormat::Gif => ".gif",
                        ImageFormat::WebP => ".webp",
                        ImageFormat::Bmp => ".bmp",
                        _ => bail!("unsupported image"),
                    }
                }
            };
            let guard = owner.index.lock().unwrap();
            check_space(&owner.private, upload.length)?;
            let mut file = tempfile::Builder::new()
                .prefix("attachment-")
                .rand_bytes(24)
                .suffix(suffix)
                .tempfile_in(&owner.private.path)?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            let path = file.into_temp_path();
            drop(guard);
            Ok(StagedUpload {
                owner,
                upload,
                path,
                _slot: slot,
            })
        })
        .await
    }

    pub async fn prepare(
        &self,
        mut body: String,
        mut uploads: Vec<StagedUpload>,
    ) -> Result<PendingSubmission> {
        ensure!(
            (1..=MAX_UPLOADS).contains(&uploads.len()),
            "invalid attachment count"
        );
        ensure!(body.len() <= MAX_TEXT_BYTES, "message too long");
        uploads.sort_unstable_by_key(|s| s.upload.index);
        ensure!(
            !uploads
                .windows(2)
                .any(|pair| pair[0].upload.index == pair[1].upload.index),
            "duplicate attachment"
        );
        let owner = self.0.clone();
        blocking(move || {
            let body_len = body.len();
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str("Attachments:");
            for staged in &uploads {
                ensure!(Arc::ptr_eq(&owner, &staged.owner), "wrong conversation");
                let name = staged.path.file_name().context("missing file")?;
                let bytes = owner.private.read(Path::new(name), staged.upload.length)?;
                ensure!(hash(&bytes) == staged.upload.sha256, "attachment changed");
                let path = staged.path.to_str().context("invalid host path")?;
                ensure!(!path.chars().any(char::is_control), "invalid host path");
                body.push_str(&format!(
                    "\n[#{}] {}",
                    staged.upload.index,
                    serde_json::to_string(path)?
                ));
            }
            ensure!(body.len() <= MAX_TEXT_BYTES, "message too long");
            Ok(PendingSubmission {
                message: body,
                body_len,
                uploads,
            })
        })
        .await
    }
}
