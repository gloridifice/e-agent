//! Path-free remote resource descriptors. Binary bodies travel separately.
use serde::{Deserialize, Serialize};

pub const MAX_RESOURCE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
pub const MAX_UPLOADS: usize = 32;

pub fn public_preview_text(text: &str) -> bool {
    use crate::tool_observation::{sensitive, PROTECTED_DETAIL};
    text.len() <= 4096
        && !text.contains(PROTECTED_DETAIL)
        && !sensitive(text)
        && crate::tool_data::literal_tool_text(text, 4096, false).is_some()
}

pub fn public_preview(preview: &crate::tool_data::ToolPreview) -> bool {
    use crate::tool_data::ToolPreviewPrimary::*;
    let safe = public_preview_text;
    preview.secondary.is_none()
        && safe(&preview.name)
        && match &preview.primary {
            Location { path, .. } => safe(path),
            Locations { paths, .. } => paths.len() <= 16 && paths.iter().all(|s| safe(s)),
            Named { tool, server } => safe(tool) && server.as_deref().is_none_or(safe),
            Search { query, path } => safe(query) && path.as_deref().is_none_or(safe),
            Command { command, .. } => safe(command),
            Json { .. } => false,
        }
}

/// Visitor-side input only. The wire carries a descriptor and bytes, never a path.
#[cfg(feature = "lan")]
pub enum UploadSource {
    File(std::path::PathBuf),
    Bytes(std::sync::Arc<[u8]>),
}

/// Selector for a projected occurrence, never a disk location or a storage identifier.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Occurrence {
    History(u64),
    Timeline {
        sequence: Option<u64>,
        activity: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResourceKey {
    pub id: [u8; 16],
    pub sha256: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ResourceKind {
    ImagePng,
    ThumbnailPng,
    /// UTF-8 JSON of a sanitized `tool_data::ToolPreview`.
    Preview,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    pub key: ResourceKey,
    pub kind: ResourceKind,
    pub length: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Publication {
    Image { full: Resource, thumbnail: Resource },
    Preview(Resource),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum UploadKind {
    File,
    Text,
    Image,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub index: u64,
    pub kind: UploadKind,
    pub length: u64,
    pub sha256: [u8; 32],
}
