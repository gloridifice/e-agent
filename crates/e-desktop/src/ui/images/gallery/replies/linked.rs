use super::*;
use crate::port::Section;
use e_runtime::remote_resources::{Occurrence, ResourceKind};
use remote::Origin;
use std::collections::HashSet;

pub(super) struct Links {
    origin: Origin,
    workspace: Option<String>,
    calls: Vec<Occurrence>,
}

fn drive(path: &str) -> bool {
    matches!(path.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'/', ..])
}

// Compare display names only. The host can use different path syntax from this computer.
fn name(raw: &str, workspace: Option<&str>) -> Option<String> {
    let path = raw.replace('\\', "/");
    let path = path.trim_start_matches("./");
    let tail = if drive(path) { &path[2..] } else { path };
    if tail.is_empty()
        || tail.starts_with("//")
        || tail.chars().any(char::is_control)
        || tail.contains(':')
        || tail.split('/').any(|part| part == "..")
    {
        return None;
    }
    let mut path = match workspace {
        Some(root) if !drive(path) && !path.starts_with('/') => {
            let root = root
                .strip_prefix(r"\\?\")
                .unwrap_or(root)
                .replace('\\', "/");
            format!("{}/{path}", root.trim_end_matches('/'))
        }
        _ => path.to_owned(),
    };
    if drive(&path) {
        path.make_ascii_lowercase();
    }
    Some(path)
}

fn destination(raw: &str) -> Option<PathBuf> {
    let path = raw.split('#').next()?;
    if path.contains('?') {
        return None;
    }
    let path = if path
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("file:///"))
    {
        let absolute = &path[7..];
        if drive(&absolute[1..]) {
            &absolute[1..]
        } else {
            absolute
        }
    } else {
        path
    };
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    name(&decoded, None).map(PathBuf::from)
}

impl Links {
    pub(super) fn for_reply(desktop: &Desktop, origin: Origin) -> Option<Self> {
        let chat = desktop.chats.get(&origin.key)?;
        let key = chat.remote.as_ref()?;
        let index = chat.transcript.index.current(origin.source)?;
        let workspace = desktop
            .devices
            .data
            .projects
            .iter()
            .find(|p| &p.key == key)
            .and_then(|p| p.path.clone());
        let calls = chat.transcript.items[..index]
            .iter()
            .rev()
            .filter_map(Item::remote_image)
            .take(64)
            .cloned()
            .collect();
        Some(Self {
            origin,
            workspace,
            calls,
        })
    }

    pub(super) async fn decode(
        self,
        input: SharedString,
        row: WeakEntity<Reply>,
        budget: ImageBudget,
    ) -> Option<Decoded> {
        let media = &self.origin.media;
        let owner = row.entity_id().as_u64();
        let root = self.workspace.as_deref();
        let mut wanted = HashSet::new();
        let mut available = HashMap::new();
        let mut photos = Vec::new();
        let key = |path: &Path| name(path.to_str()?, root);
        let fallback = {
            let _permit = budget.decoders.acquire().await.ok()?;
            images::prepare_with(&input, owner, destination, |path| {
                wanted.insert(key(path)?);
                None
            })
        };
        for call in self.calls {
            if wanted.is_empty() || !row.is_upgradable() || media.0.is_closed() {
                break;
            }
            let Some(bytes) = media.read(call.clone(), ResourceKind::Preview).await else {
                continue;
            };
            let Ok(detail) = crate::live::remote_preview(&bytes) else {
                continue;
            };
            let Some(path) = detail
                .sections
                .iter()
                .find_map(|(range, kind)| {
                    matches!(kind, Section::Path).then(|| &detail.raw[range.clone()])
                })
                .and_then(|s| name(s, root))
            else {
                continue;
            };
            if !wanted.remove(&path) {
                continue;
            }
            let Some(bytes) = media.read(call.clone(), ResourceKind::ThumbnailPng).await else {
                continue;
            };
            let _permit = budget.decoders.acquire().await.ok()?;
            let Some(image) = std::panic::catch_unwind(|| decode_limited(&bytes, 256, 256 * 256))
                .ok()
                .flatten()
            else {
                continue;
            };
            let Ok(memory) = budget
                .reply_bytes
                .clone()
                .try_acquire_many_owned(image.width() * image.height() * 4)
            else {
                break;
            };
            available.insert(path, photos.len());
            photos.push((
                DecodedPhoto::Remote(self.origin.clone(), call, render_image(image)),
                memory,
            ));
        }
        let display = if available.is_empty() {
            fallback?
        } else {
            let _permit = budget.decoders.acquire().await.ok()?;
            images::prepare_with(&input, owner, destination, |path| {
                available.get(&key(path)?).copied()
            })?
        };
        Some((display, photos))
    }
}
