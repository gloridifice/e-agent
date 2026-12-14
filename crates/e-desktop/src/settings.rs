use crate::{layout::Layout, port::Key};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub fraction: f32,
    pub hidden: bool,
    pub selected: Option<usize>,
    pub source: bool,
}
impl Default for Preview {
    fn default() -> Self {
        Self {
            fraction: 0.4,
            hidden: false,
            selected: None,
            source: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Settlement {
    Hidden,
    Watching,
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub layout: Layout,
    pub tabs: HashMap<Key, String>,
    pub preview: HashMap<String, Preview>,
    pub aliases: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub attachment_receipts: crate::attachments::Receipts,
    #[serde(default)]
    pub settled: HashMap<String, Settlement>,
    pub projects: Vec<PathBuf>,
    #[serde(default)]
    pub hidden_projects: HashSet<PathBuf>,
    pub collapsed: HashSet<PathBuf>,
    pub reduced: bool,
    #[serde(default = "default_thumbnails")]
    pub thumbnails: bool,
    #[serde(default)]
    pub language: crate::i18n::Language,
    #[serde(default)]
    pub theme: crate::theme::Preset,
}

fn default_thumbnails() -> bool {
    true
}

pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("EAGENT_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            directories::BaseDirs::new().map(|dirs| {
                if cfg!(target_os = "macos") {
                    dirs.home_dir().join(".config/e")
                } else {
                    dirs.config_dir().join("e")
                }
            })
        })
}

impl Saved {
    pub fn path(demo: bool, state: Option<&Path>) -> anyhow::Result<PathBuf> {
        let dir = state
            .map(Path::to_owned)
            .or_else(config_dir)
            .ok_or_else(|| anyhow::anyhow!("Cannot locate the configuration directory"))?;
        Ok(dir.join(if demo {
            "desktop-demo-v1.json"
        } else {
            "desktop-v1.json"
        }))
    }
    pub fn load(path: &Path) -> Option<Self> {
        let mut saved: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let ids: HashSet<_> = saved.tabs.values().collect();
        let keys = saved
            .layout
            .docks()
            .into_iter()
            .flat_map(|d| d.tabs.iter().copied())
            .filter(|k| *k != 0)
            .collect::<HashSet<_>>();
        if !saved.layout.valid()
            || keys.len() != saved.tabs.len()
            || !keys.iter().all(|k| saved.tabs.contains_key(k))
            || ids.len() != saved.tabs.len()
            || saved.tabs.len() > crate::port::MAX_OPEN_SESSIONS
            || saved.tabs.keys().any(|k| *k == 0 || *k > u64::MAX / 2)
        {
            return None;
        }
        saved
            .settled
            .retain(|id, _| !id.is_empty() && !ids.contains(id));
        saved
            .preview
            .retain(|_, p| (0.05..=0.95).contains(&p.fraction));
        Some(saved)
    }
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}
