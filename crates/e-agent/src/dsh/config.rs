//! Filesystem persistence for shared frontend configuration.
//!
//! The strict UI schema and embedded defaults are owned by `e-tui`; this
//! adapter owns platform paths and disk effects only.

use std::path::PathBuf;

pub use e_tui::Config;

/// Shared frontend configuration, using `~/.config/e` on macOS too.
pub fn config_dir() -> PathBuf {
    user_config_dir().unwrap_or_else(|| PathBuf::from(".e"))
}

pub fn user_config_dir() -> Option<PathBuf> {
    e_server::storage::config_root()
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

/// Theme files live beside the shared config.
pub fn themes_dir() -> PathBuf {
    config_dir().join("themes")
}

pub fn load() -> Config {
    let path = config_path();
    let mut config = match std::fs::read_to_string(&path) {
        Ok(text) => Config::user_toml_or_default(&text),
        Err(_) => Config::default(),
    };
    config.config_path_display = path.display().to_string();
    let key_path = config_dir().join("key_mapping.toml");
    let mapping = match std::fs::read_to_string(&key_path) {
        Ok(text) => e_tui::key_mapping::KeyMapping::from_user_toml(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(error) => Err(error.to_string()),
    };
    match mapping {
        Ok(mapping) => config.key_mapping = mapping,
        Err(error) => config.key_mapping_error = Some(format!("{}: {error}", key_path.display())),
    }
    config
}

pub fn save(config: &Config) -> Result<(), String> {
    let path = config_path();
    let edit = e_server::storage::ConfigEdit::begin(&path).map_err(|e| e.to_string())?;
    let mut config = config.clone();
    let mut document = toml::Table::new();
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            document = toml::from_str(&text).map_err(|e| e.to_string())?;
            config.agents = toml::from_str::<e_runtime::AgentSettings>(&text)
                .map_err(|e| e.to_string())?
                .agents
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    document.extend(toml::Table::try_from(&config).map_err(|e| e.to_string())?);
    let text = toml::to_string_pretty(&document).map_err(|error| error.to_string())?;
    edit.persist(&text).map_err(|error| error.to_string())
}
