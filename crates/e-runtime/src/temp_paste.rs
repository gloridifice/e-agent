//! Blocking scratch-file writes for local composer imports.

use std::{io::Write, path::PathBuf};

pub fn save_text(text: &str) -> Result<PathBuf, String> {
    if text.len() > 8 * 1024 * 1024 {
        return Err("Paste exceeds 8 MiB".into());
    }
    save("e-paste-", ".txt", text.as_bytes())
}

pub fn save_png(png: &[u8]) -> Result<PathBuf, String> {
    save("pi-clipboard-", ".png", png)
}

fn save(prefix: &str, suffix: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = std::path::absolute(std::env::temp_dir()).map_err(|error| error.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(suffix)
        .tempfile_in(dir)
        .map_err(|error| error.to_string())?;
    if file
        .path()
        .to_str()
        .is_none_or(|path| path.chars().any(char::is_control))
    {
        return Err("Temporary file path cannot be represented as text".into());
    }
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.keep()
        .map(|(_, path)| path)
        .map_err(|error| error.error.to_string())
}
