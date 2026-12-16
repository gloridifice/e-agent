use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// Lock a stable sibling, not config.toml: committing replaces the file itself.
pub struct ConfigEdit<'a> {
    path: &'a Path,
    _lock: fs::File,
}

impl<'a> ConfigEdit<'a> {
    pub fn begin(path: &'a Path) -> io::Result<Self> {
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(dir)?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("config.toml.lock"))?;
        file.try_lock().map_err(io::Error::from)?;
        Ok(Self { path, _lock: file })
    }

    pub fn persist(self, output: &str) -> io::Result<()> {
        let mut tmp =
            tempfile::NamedTempFile::new_in(self.path.parent().expect("checked config directory"))?;
        tmp.write_all(output.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.path)?;
        Ok(())
    }
}
