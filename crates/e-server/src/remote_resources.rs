//! Host-only publication. The broker owns one handle per conversation and checks
//! membership on every operation; neither publication references nor paths are RPCs.
mod files;
#[cfg(test)]
mod tests;
mod uploads;

use crate::storage::{ensure_private_directory, root, Conversation};
use anyhow::{bail, ensure, Context, Result};
use e_runtime::{
    agent::ToolActivity,
    remote_resources::{
        Publication, Resource, ResourceKey, ResourceKind, MAX_IMAGE_PIXELS, MAX_RESOURCE_BYTES,
    },
    tool_data::{literal_tool_text, ToolPreview, ToolPreviewPrimary},
    tool_observation::{sensitive, PROTECTED_DETAIL},
};
use files::Directory;
use image::{DynamicImage, ImageFormat, ImageReader};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::Semaphore;
pub use uploads::{PendingSubmission, StagedUpload};

const MAX_REFERENCES: usize = 1024;
const MAX_INDEX: u64 = 2 * 1024 * 1024;
const MAX_DISK: u64 = 512 * 1024 * 1024;
static WORKERS: Semaphore = Semaphore::const_new(3);

#[derive(Default, Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Index {
    publications: BTreeMap<String, Publication>,
    accepted: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    prompt_bodies: BTreeMap<String, usize>,
}

#[derive(Clone)]
pub struct ConversationResources(Arc<Owner>);

struct Owner {
    workspace: Directory,
    private: Directory,
    index: Mutex<Index>,
    // Projection must not wait for file I/O under the index writer lock.
    prompt_bodies: std::sync::RwLock<BTreeMap<String, usize>>,
    _writer: fs::File,
    _lease: Conversation,
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let permit = tokio::time::timeout(std::time::Duration::from_secs(1), WORKERS.acquire())
        .await
        .context("resource workers busy")??;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await?
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        write!(s, "{b:02x}").unwrap();
        s
    })
}

fn check_space(directory: &Directory, extra: u64) -> Result<()> {
    directory.verify()?;
    let mut total = extra;
    for (n, file) in fs::read_dir(&directory.path)?.enumerate() {
        let meta = file?.metadata()?;
        ensure!(
            n < 4096 && meta.is_file(),
            "invalid resource directory or file count"
        );
        total = total.saturating_add(meta.len());
        ensure!(total <= MAX_DISK, "resource quota exceeded");
    }
    Ok(())
}

impl Index {
    fn persist(&self, directory: &Directory) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() as u64 <= MAX_INDEX, "index too large");
        check_space(directory, bytes.len() as u64)?;
        let mut tmp = tempfile::Builder::new()
            .prefix("index-tmp-")
            .tempfile_in(&directory.path)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(directory.path.join("index.json"))?;
        Ok(())
    }

    fn recover(directory: &Directory) -> Result<(Self, fs::File)> {
        let path = directory.path.join("owner.lock");
        root::check_if_exists(&path, false)?;
        let writer = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        writer.try_lock().context("resources already open")?;
        let index: Self = if root::check_if_exists(&directory.path.join("index.json"), false)? {
            serde_json::from_slice(&directory.read(Path::new("index.json"), MAX_INDEX)?)?
        } else {
            Self::default()
        };
        ensure!(
            index.publications.len() <= MAX_REFERENCES,
            "invalid resource index"
        );
        let published: BTreeSet<_> = entries(&index).map(|r| hex(&r.key.id)).collect();
        for (n, entry) in fs::read_dir(&directory.path)?.enumerate() {
            ensure!(n < 4096, "too many resource files");
            let entry = entry?;
            root::check(&entry.path(), false)?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("invalid resource name"))?;
            if name.starts_with("index-tmp-")
                || (name.starts_with("attachment-") && !index.accepted.contains(&name))
                || (name.len() == 32
                    && name.bytes().all(|b| b.is_ascii_hexdigit())
                    && !published.contains(&name))
            {
                fs::remove_file(entry.path())?;
            }
        }
        Ok((index, writer))
    }
}

impl ConversationResources {
    pub(crate) async fn has_index(lease: &Conversation) -> Result<bool> {
        let path = lease
            .store()
            .root
            .join("remote-resources")
            .join(lease.id().as_str());
        Ok(tokio::fs::try_exists(path.join("index.json")).await?)
    }

    /// Share one owner across all authorized subscribers; retire it on workspace change.
    pub async fn open(lease: &Conversation) -> Result<Self> {
        let workspace = lease.info().await?.workspace;
        let lease = lease.clone();
        blocking(move || {
            let workspace = Directory::open(workspace)?;
            let parent = lease.store().root.join("remote-resources");
            ensure_private_directory(&parent)?;
            let path = parent.join(lease.id().as_str());
            ensure_private_directory(&path)?;
            let private = Directory::open(path)?;
            let (index, writer) = Index::recover(&private)?;
            Ok(Self(Arc::new(Owner {
                workspace,
                private,
                prompt_bodies: std::sync::RwLock::new(index.prompt_bodies.clone()),
                index: Mutex::new(index),
                _writer: writer,
                _lease: lease,
            })))
        })
        .await
    }

    /// `reference` is an actor-assigned immutable occurrence (record and slot),
    /// not a filename. Replaying it never rereads a changed workspace file.
    pub async fn publish_image(&self, reference: &str, target: PathBuf) -> Result<Publication> {
        self.publish(reference, move |owner| {
            let relative = target
                .strip_prefix(&owner.workspace.path)
                .unwrap_or(&target);
            let format = ImageFormat::from_path(relative)?;
            let bytes = owner.workspace.read(relative, MAX_RESOURCE_BYTES)?;
            let image = decode(&bytes, Some(format))?;
            let full = png(&image)?;
            let thumbnail = png(&image.thumbnail(256, 256))?;
            Ok(vec![
                (ResourceKind::ImagePng, full),
                (ResourceKind::ThumbnailPng, thumbnail),
            ])
        })
        .await
    }

    #[cfg(feature = "lan")]
    /// A history record can reopen a published image, never resolve its display operand.
    pub(crate) async fn saved_image(&self, call: &str) -> Result<Publication> {
        let reference = hex(&hash(call.as_bytes()));
        let owner = self.0.clone();
        blocking(move || {
            owner
                .index
                .lock()
                .unwrap()
                .publications
                .get(&reference)
                .copied()
                .filter(|p| matches!(p, Publication::Image { .. }))
                .context("image not published")
        })
        .await
    }

    /// Only the compact, actor-projected call is eligible, never a snapshot or provider body.
    pub async fn publish_preview(
        &self,
        reference: &str,
        activity: &ToolActivity,
    ) -> Result<Publication> {
        let preview = sanitized(activity)?;
        self.publish(reference, move |_| {
            Ok(vec![(ResourceKind::Preview, serde_json::to_vec(&preview)?)])
        })
        .await
    }

    async fn publish(
        &self,
        reference: &str,
        make: impl FnOnce(&Owner) -> Result<Vec<(ResourceKind, Vec<u8>)>> + Send + 'static,
    ) -> Result<Publication> {
        ensure!(
            !reference.is_empty() && reference.len() <= 512,
            "invalid occurrence"
        );
        let reference = hex(&hash(reference.as_bytes()));
        let owner = self.0.clone();
        blocking(move || {
            {
                let index = owner.index.lock().unwrap();
                if let Some(saved) = index.publications.get(&reference) {
                    return Ok(*saved);
                }
                ensure!(
                    index.publications.len() < MAX_REFERENCES,
                    "too many references"
                );
            }
            let bodies = make(&owner)?;
            let mut index = owner.index.lock().unwrap();
            if let Some(saved) = index.publications.get(&reference) {
                return Ok(*saved);
            }
            ensure!(
                index.publications.len() < MAX_REFERENCES,
                "too many references"
            );
            let mut resources = Vec::new();
            let mut pending = Vec::new();
            for (kind, bytes) in bodies {
                let sha256 = hash(&bytes);
                if let Some(resource) =
                    entries(&index).find(|r| r.kind == kind && r.key.sha256 == sha256)
                {
                    resources.push(resource);
                    continue;
                }
                let length = bytes.len() as u64;
                ensure!(length <= MAX_RESOURCE_BYTES, "oversized resource");
                let mut id = [0; 16];
                getrandom::fill(&mut id).map_err(|_| anyhow::anyhow!("no entropy"))?;
                check_space(&owner.private, length)?;
                let path = owner.private.path.join(hex(&id));
                let mut file = fs::File::create_new(&path)?;
                pending.push(tempfile::TempPath::try_from_path(path)?);
                file.write_all(&bytes)?;
                file.sync_all()?;
                resources.push(Resource {
                    kind,
                    key: ResourceKey { id, sha256 },
                    length,
                });
            }
            let publication = match resources.as_slice() {
                [preview] => Publication::Preview(*preview),
                [full, thumbnail] => Publication::Image {
                    full: *full,
                    thumbnail: *thumbnail,
                },
                _ => unreachable!(),
            };
            let mut next = index.clone();
            next.publications.insert(reference, publication);
            next.persist(&owner.private)?;
            for path in &mut pending {
                path.disable_cleanup(true);
            }
            *index = next;
            Ok(publication)
        })
        .await
    }

    pub async fn read(&self, key: ResourceKey) -> Result<Vec<u8>> {
        let owner = self.0.clone();
        blocking(move || {
            let resource = entries(&owner.index.lock().unwrap())
                .find(|r| r.key == key)
                .context("resource unavailable")?;
            let bytes = owner
                .private
                .read(Path::new(&hex(&resource.key.id)), MAX_RESOURCE_BYTES)?;
            ensure!(
                bytes.len() as u64 == resource.length && hash(&bytes) == key.sha256,
                "resource changed"
            );
            Ok(bytes)
        })
        .await
    }
}

fn entries(index: &Index) -> impl Iterator<Item = Resource> + '_ {
    index
        .publications
        .values()
        .flat_map(|entry| match *entry {
            Publication::Image { full, thumbnail } => [Some(full), Some(thumbnail)],
            Publication::Preview(preview) => [Some(preview), None],
        })
        .flatten()
}

fn sanitized(activity: &ToolActivity) -> Result<ToolPreview> {
    use ToolPreviewPrimary::*;
    let safe = |text: &str| {
        text.len() <= 4096
            && !text.contains(PROTECTED_DETAIL)
            && !sensitive(text)
            && literal_tool_text(text, 4096, false).is_some()
    };
    let preview = activity.preview.as_ref().context("no public preview")?;
    ensure!(
        safe(&activity.label)
            && (activity.summary.is_empty() || safe(&activity.summary))
            && safe(&preview.name),
        "private preview"
    );
    ensure!(
        match &preview.primary {
            Location { path, .. } => safe(path),
            Locations { paths, .. } => paths.len() <= 16 && paths.iter().all(|s| safe(s)),
            Named { tool, server } => safe(tool) && server.as_deref().is_none_or(safe),
            Search { query, path } => safe(query) && path.as_deref().is_none_or(safe),
            Command { command, .. } => safe(command),
            Json { .. } => false,
        },
        "private preview"
    );
    Ok(ToolPreview {
        name: preview.name.clone(),
        primary: preview.primary.clone(),
        secondary: None,
    })
}

fn decode(bytes: &[u8], expected: Option<ImageFormat>) -> Result<DynamicImage> {
    let format = image::guess_format(bytes)?;
    ensure!(
        expected.is_none_or(|f| f == format)
            && matches!(
                format,
                ImageFormat::Png
                    | ImageFormat::Jpeg
                    | ImageFormat::WebP
                    | ImageFormat::Gif
                    | ImageFormat::Bmp
            ),
        "unsupported image"
    );
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = image::ImageDecoder::dimensions(&decoder);
    ensure!(
        w != 0 && h != 0 && u64::from(w) * u64::from(h) <= MAX_IMAGE_PIXELS,
        "invalid image dimensions"
    );
    Ok(DynamicImage::from_decoder(decoder)?)
}

fn png(image: &DynamicImage) -> Result<Vec<u8>> {
    #[derive(Default)]
    struct Bounded(Vec<u8>);
    impl Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.0.len() + bytes.len() > MAX_RESOURCE_BYTES as usize {
                return Err(std::io::Error::other("encoded image too large"));
            }
            self.0.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut bytes = Bounded::default();
    image.write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes))?;
    Ok(bytes.0)
}
