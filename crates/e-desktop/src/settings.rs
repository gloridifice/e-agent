use crate::{layout::Layout, port::Key};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusWidth {
    #[default]
    Auto,
    Fraction(f32),
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub fraction: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_width: Option<StatusWidth>,
    pub hidden: bool,
    #[serde(serialize_with = "legacy_selection")]
    pub selected: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_history: Option<u64>,
}
fn legacy_selection<S: serde::Serializer>(
    _: &Option<usize>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_none()
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            fraction: 0.4,
            status_width: None,
            hidden: false,
            selected: None,
            selected_history: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Settlement {
    Hidden,
    Watching,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct AttachmentStyle {
    pub thumbnails: bool,
    pub rotate_attachments: bool,
    pub align_attachment_badges: bool,
}

impl Default for AttachmentStyle {
    fn default() -> Self {
        Self {
            thumbnails: true,
            rotate_attachments: true,
            align_attachment_badges: true,
        }
    }
}

mod reminders;
mod visibility;
pub(crate) use reminders::Reminders;
pub(crate) use visibility::Visibility;

fn remote_preference_key(domain: &[u8], parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;

    let mut hash = Sha256::new();
    hash.update(domain);
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    let mut key = String::with_capacity(64);
    for byte in hash.finalize() {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanSharing {
    pub enabled: bool,
    pub address: std::net::SocketAddrV4,
    pub name: String,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub(crate) struct BotUnread {
    through: u64,
    pub count: u64,
}

impl BotUnread {
    pub fn receive(&mut self, sequence: u64) {
        if sequence > self.through {
            self.through = sequence;
            self.count = self.count.saturating_add(1);
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub layout: Layout,
    pub tabs: HashMap<Key, String>,
    pub preview: HashMap<String, Preview>,
    pub aliases: HashMap<String, String>,
    #[serde(default)]
    pub voice: crate::voice::Config,
    #[serde(default)]
    pub(crate) alerts: crate::desktop::alerts::Preferences,
    #[serde(default)]
    pub terminal: crate::shell::ShellConfig,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub attachment_receipts: crate::attachments::Receipts,
    #[serde(default)]
    pub settled: HashMap<String, Settlement>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub shown_bot_targets: HashSet<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub hidden_at_ms: HashMap<String, i64>,
    #[serde(default, skip_serializing_if = "Visibility::is_empty")]
    pub remote_visibility: Visibility,
    #[serde(default, skip_serializing_if = "Reminders::is_empty")]
    pub reminders: Reminders,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(crate) bot_unread: HashMap<String, BotUnread>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_sharing: Option<LanSharing>,
    pub projects: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub session_order: HashMap<PathBuf, Vec<String>>,
    #[serde(default)]
    pub temporary_root: Option<PathBuf>,
    #[serde(default)]
    pub hidden_projects: HashSet<PathBuf>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub hidden_project_at_ms: HashMap<PathBuf, i64>,
    pub collapsed: HashSet<PathBuf>,
    pub reduced: bool,
    #[serde(default = "enabled_by_default")]
    pub show_key_hints: bool,
    #[serde(default = "enabled_by_default")]
    pub mask_sensitive_previews: bool,
    #[serde(default)]
    pub compact_tool_calls: bool,
    #[serde(default)]
    pub show_activity_icons: bool,
    #[serde(default)]
    pub edit_overview: bool,
    #[serde(default = "enabled_by_default")]
    pub align_chat_with_sidebar: bool,
    #[serde(flatten)]
    pub attachment_style: AttachmentStyle,
    #[serde(default)]
    pub language: crate::i18n::Language,
    #[serde(default)]
    pub theme: crate::theme::Preset,
    #[serde(default)]
    pub typography: crate::typography::Typography,
}

fn enabled_by_default() -> bool {
    true
}

pub fn config_dir() -> Option<PathBuf> {
    e_agent_store::offline::config_root()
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
        saved.preview.retain(|_, p| {
            if let Some(StatusWidth::Fraction(f)) = p.status_width
                && !(0.05..=0.95).contains(&f)
            {
                p.status_width = Some(StatusWidth::Auto);
            }
            (0.05..=0.95).contains(&p.fraction)
        });
        Some(saved)
    }
    pub fn stage(&self, path: &Path) -> anyhow::Result<tempfile::TempPath> {
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir)?;
        let tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(tmp.as_file(), self)?;
        Ok(tmp.into_temp_path())
    }
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        self.stage(path)?.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, Preview, Saved};

    #[test]
    fn legacy_appearance_defaults_and_independent_preferences_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-v1.json");
        let legacy = serde_json::json!({
            "layout": Layout::new(vec![]), "tabs": {}, "preview": {}, "aliases": {},
            "projects": [], "collapsed": [], "reduced": false, "thumbnails": false,
        });
        std::fs::write(&path, legacy.to_string()).unwrap();
        let mut saved = Saved::load(&path).unwrap();
        use crate::desktop::alerts::Mode;
        assert_eq!(
            saved.alerts.mode,
            if cfg!(any(windows, target_os = "macos")) {
                Mode::System
            } else {
                Mode::Off
            }
        );
        saved.alerts.mode = Mode::Sound;
        saved.alerts.volume = 35;
        saved.alerts.completed = false;
        assert!(saved.show_key_hints);
        assert!(saved.mask_sensitive_previews);
        assert!(!saved.compact_tool_calls);
        assert!(!saved.show_activity_icons);
        assert!(saved.align_chat_with_sidebar);
        assert!(!saved.attachment_style.thumbnails);
        assert!(saved.attachment_style.rotate_attachments);
        assert!(saved.attachment_style.align_attachment_badges);
        saved.show_key_hints = false;
        saved.mask_sensitive_previews = false;
        saved.compact_tool_calls = true;
        saved.align_chat_with_sidebar = false;
        saved.attachment_style.align_attachment_badges = false;
        for show_activity_icons in [true, false] {
            saved.show_activity_icons = show_activity_icons;
            saved.save(&path).unwrap();
            let restored = Saved::load(&path).unwrap();
            assert_eq!(restored.alerts.mode, Mode::Sound);
            assert_eq!(restored.alerts.volume, 35);
            assert!(!restored.alerts.completed && restored.alerts.approval);
            assert!(!restored.show_key_hints);
            assert!(!restored.mask_sensitive_previews);
            assert!(restored.compact_tool_calls);
            assert_eq!(restored.show_activity_icons, show_activity_icons);
            assert!(!restored.align_chat_with_sidebar);
            let restored = restored.attachment_style;
            assert!(!restored.thumbnails);
            assert!(restored.rotate_attachments);
            assert!(!restored.align_attachment_badges);
        }
    }

    #[test]
    fn legacy_preview_source_flag_is_ignored_without_losing_layout() {
        let old = r#"{"fraction":0.6,"hidden":true,"selected":7,"source":true}"#;
        let mut restored: Preview = serde_json::from_str(old).unwrap();
        assert_eq!(restored.selected, Some(7));
        restored.selected_history = Some(42);
        assert_eq!(
            serde_json::to_value(restored).unwrap(),
            serde_json::json!({
                "fraction": 0.6_f32, "hidden": true, "selected": null, "selected_history": 42,
            })
        );
    }
}
