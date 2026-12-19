//! Path-free remote resource descriptors. Binary bodies travel separately.
use serde::{Deserialize, Serialize};

pub const MAX_RESOURCE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
pub const MAX_UPLOADS: usize = 32;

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
