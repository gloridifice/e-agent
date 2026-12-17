use std::path::{Path, PathBuf};

use e_tui::Config;

/// Shared frontend configuration, using `~/.config/e` on macOS too.
pub fn config_dir() -> PathBuf {
    user_config_dir().unwrap_or_else(|| PathBuf::from(".e"))
}

pub(crate) fn user_config_dir() -> Option<PathBuf> {
    e_agent::storage::config_root()
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

pub fn themes_dir() -> PathBuf {
    config_dir().join("themes")
}

pub(crate) fn load() -> Config {
    let path = config_path();
    let mut config = match std::fs::read_to_string(&path) {
        Ok(text) => Config::user_toml_or_default(&text),
        Err(_) => Config::default(),
    };
    config.auto_approve = e_server::permissions::preference().unwrap_or(false);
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

pub fn save(config: &Config, frontend: e_tui::FrontendKind) -> Result<(), String> {
    let path = config_path();
    if frontend == e_tui::FrontendKind::Dsh {
        save_shared(&path, config, false)
    } else {
        save_to(&path, config)
    }
}

fn save_to(path: &std::path::Path, config: &Config) -> Result<(), String> {
    save_shared(path, config, true)
}

fn save_shared(path: &Path, config: &Config, preserve_mode: bool) -> Result<(), String> {
    let edit = e_agent::storage::ConfigEdit::begin(path).map_err(|e| e.to_string())?;
    let source = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    let persisted = Config::from_user_toml(&source)?;
    let mut config = config.unscoped();
    if preserve_mode {
        // Only the DSH frontend may update the DSH default mode.
        config.default_mode = persisted.default_mode;
    }
    config.file_opener = persisted.file_opener;
    config.agents = persisted.agents;
    let mut document = toml::from_str::<toml::Table>(&source).map_err(|e| e.to_string())?;
    document.extend(toml::Table::try_from(&config).map_err(|e| e.to_string())?);
    let text = toml::to_string_pretty(&document).map_err(|error| error.to_string())?;
    edit.persist(&text).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_marks_survive_restart_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let pi = e_runtime::BackendId::Pi;
        let reload = || Config::user_toml_or_default(&std::fs::read_to_string(&path).unwrap());
        let mut config = Config::default().for_backend(pi.name());
        config.toggle_route_mark('s', pi, "p", "m");
        save_to(&path, &config).unwrap();
        let mut restored = reload().for_backend(pi.name());
        assert_eq!(restored.route_letter(pi, "p", "m"), Some('s'));
        restored.toggle_route_mark('s', pi, "p", "m");
        save_to(&path, &restored).unwrap();
        assert_eq!(reload().route_letter(pi, "p", "m"), None);
    }

    #[test]
    fn saving_shared_settings_preserves_dsh_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("e/config.toml");
        let mut config = Config {
            default_mode: "pi".into(),
            theme: "dracula".into(),
            ..Config::default()
        };

        config.model_default_efforts.set("p", "m", "high");
        save_to(&path, &config).unwrap();
        let saved = Config::user_toml_or_default(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(saved.model_default_efforts.get("p", "m"), Some("high"));
        assert_eq!(saved.default_mode, Config::default().default_mode);
        assert_eq!(saved.theme, config.theme);

        std::fs::write(
            &path,
            "default_mode = 'minimal'\n[agents]\ndisabled = ['pi']\n[permissions]\nauto_approve = false\n",
        )
        .unwrap();
        let concurrent_edit = e_agent::storage::ConfigEdit::begin(&path).unwrap();
        assert!(save_to(&path, &config).is_err());
        drop(concurrent_edit);
        save_to(&path, &config).unwrap();
        let saved = Config::user_toml_or_default(&std::fs::read_to_string(&path).unwrap());
        let document: toml::Table =
            toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            document["permissions"]["auto_approve"].as_bool(),
            Some(false)
        );
        assert_eq!(saved.default_mode, "minimal");
        assert!(!saved.agents.contains(e_runtime::BackendId::Pi));
        assert_eq!(saved.theme, config.theme);
        assert_eq!(saved.model_default_efforts.get("p", "m"), Some("high"));
    }
}
