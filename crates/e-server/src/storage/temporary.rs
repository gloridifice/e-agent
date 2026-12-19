use super::*;
use e_runtime::shared_session::Route;

impl Store {
    pub async fn create_temporary(
        &self,
        parent: Option<PathBuf>,
        route: Route,
        dsh_mode: Option<String>,
    ) -> Result<(ConversationId, PathBuf)> {
        self.request(move |db| {
            let id = ConversationId::random()?;
            let parent = parent.map(e_runtime::platform::paths::storage_path)
                .unwrap_or_else(|| db.root.join("cache/temporary-sessions"));
            workspace_path(&parent)?;
            if parent.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                return Err(Error::UnsafePath(parent));
            }
            let tx = db.sql.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
                if !root::check_if_exists(dir, true)? { root::ensure_directory(dir)?; }
            }
            reject_nested(&tx, &parent)?;
            let path = parent.join(id.as_str());
            let workspace = workspace_path(&path)?;
            fs::create_dir(&path)?;
            let publish = || -> Result<()> {
                let identity = identity(&path)?;
                tx.execute("INSERT INTO conversations(id, workspace, title, shared_route, saved) VALUES(?,?,?,?,1)",
                    params![id, workspace, DEFAULT_CONVERSATION_TITLE, serde_json::to_string(&route)?])?;
                tx.execute(
                    "INSERT INTO temporary_sessions(conversation, workspace, identity, dsh_mode) VALUES(?,?,?,?)",
                    params![id, workspace, identity, dsh_mode],
                )?;
                tx.commit()?;
                Ok(())
            };
            if let Err(error) = publish() {
                let _ = fs::remove_dir(&path);
                return Err(error);
            }
            Ok((id,path))
        }).await
    }

    pub async fn delete_temporary(&self, id: ConversationId) -> Result<()> {
        self.request(move |db| {
            let workspace = db.active(&id)?.workspace;
            db.delete_group(&workspace_path(&workspace)?, Some(&id))
        })
        .await
    }

    pub(crate) async fn check_ordinary_workspace(&self, cwd: PathBuf) -> Result<()> {
        self.request(move |db| reject_nested(&db.sql, &cwd)).await
    }
}

impl Conversation {
    pub(crate) async fn temporary(&self) -> Result<bool> {
        self.request(|db, id| {
            let owned = db
                .sql
                .query_row(
                    "SELECT workspace, identity FROM temporary_sessions WHERE conversation=?",
                    [id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?;
            let Some((workspace, expected)) = owned else {
                return Ok(false);
            };
            let path = PathBuf::from(workspace);
            for dir in path.ancestors() {
                root::check(dir, true)?;
            }
            if db.active(id)?.workspace != path || identity(&path)? != expected {
                return Err(Error::UnsafePath(path));
            }
            Ok(true)
        })
        .await
    }

    pub(crate) async fn temporary_dsh_mode(&self) -> Result<Option<String>> {
        self.request(|db, id| {
            Ok(db.sql.query_row(
                "SELECT dsh_mode FROM temporary_sessions WHERE conversation=?",
                [id],
                |r| r.get(0),
            )?)
        })
        .await
    }
}

pub(super) fn is_temporary(sql: &rusqlite::Connection, id: &ConversationId) -> Result<bool> {
    Ok(sql.query_row(
        "SELECT EXISTS(SELECT 1 FROM temporary_sessions WHERE conversation=?)",
        [id],
        |r| r.get(0),
    )?)
}

pub(super) fn reject_nested(sql: &rusqlite::Connection, path: &Path) -> Result<()> {
    let mut stmt = sql.prepare("SELECT workspace FROM temporary_sessions")?;
    let mut canonical = None;
    for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
        let owned = PathBuf::from(row?);
        let path = canonical
            .get_or_insert_with(|| path.canonicalize().unwrap_or_else(|_| path.to_owned()));
        if path.starts_with(owned.canonicalize().unwrap_or(owned)) {
            return Err(Error::Maintenance(
                ConflictReason::WorkspaceOwnership,
                "workspace belongs to a temporary conversation",
            ));
        }
    }
    Ok(())
}

pub(super) fn remove_workspace(
    sql: &rusqlite::Connection,
    id: &ConversationId,
    workspace: &str,
    ids: &[(ConversationId, String)],
) -> Result<()> {
    let path = Path::new(workspace);
    let expected: String = sql
        .query_row(
            "SELECT identity FROM temporary_sessions WHERE conversation=? AND workspace=?",
            params![id, workspace],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Maintenance(
            ConflictReason::WorkspaceOwnership,
            "not a temporary workspace",
        ))?;
    if !path.is_absolute()
        || path.file_name().and_then(|s| s.to_str()) != Some(id.as_str())
        || !ids.iter().any(|(key, _)| key == id)
    {
        return Err(Error::UnsafePath(path.into()));
    }
    for dir in path.ancestors().skip(1) {
        root::check(dir, true)?;
    }
    if !root::check_if_exists(path, true)? {
        return Ok(());
    }
    let canonical = path.canonicalize()?;
    let mut stmt =
        sql.prepare("SELECT id, workspace, delegated_task IS NULL FROM conversations")?;
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, ConversationId>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, bool>(2)?,
        ))
    })? {
        let (other, cwd, top) = row?;
        if other == *id || (!top && ids.iter().any(|(key, _)| *key == other)) {
            continue;
        }
        let cwd = Path::new(&cwd);
        if cwd.starts_with(path) || cwd.canonicalize().is_ok_and(|p| p.starts_with(&canonical)) {
            return Err(Error::Maintenance(
                ConflictReason::WorkspaceOwnership,
                "another conversation uses this workspace",
            ));
        }
    }
    // Hold the verified directory against rename while removing its contents.
    #[cfg(windows)]
    let guard = directory_handle(path)?;
    if identity(path)? != expected {
        return Err(Error::UnsafePath(path.into()));
    }
    #[cfg(windows)]
    use std::os::windows::fs::FileTypeExt;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        #[cfg(windows)]
        if kind.is_symlink_dir() {
            fs::remove_dir(entry.path())?;
            continue;
        }
        if kind.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    #[cfg(windows)]
    drop(guard);
    fs::remove_dir(path)?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn directory_handle(path: &Path) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    Ok(fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?)
}

#[cfg(windows)]
pub(crate) fn identity(path: &Path) -> Result<String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    let file = directory_handle(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle remains live and info is writable for the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Error::UnsafePath(path.into()));
    }
    Ok(format!(
        "{}:{}:{}:{}:{}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    ))
}

#[cfg(unix)]
pub(crate) fn identity(path: &Path) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path)?;
    Ok(format!("{}:{}:{:?}", m.dev(), m.ino(), m.created()?))
}
