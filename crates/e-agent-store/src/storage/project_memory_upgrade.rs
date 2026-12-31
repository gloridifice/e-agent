use super::{root, ConversationId, Error, RecordId, Result};
use rusqlite::Transaction;
use serde::Serialize;
use std::{collections::BTreeMap, fs, io::Write, path::Path};

const INVALID: Error = Error::Invalid("cannot verify legacy project memory ownership or contents");
const DIRECTORY: &str = "project-memory-upgrade";
const BACKUP: &str = "bot-facts-v1.json";
const STAGING: &str = "bot-facts-v1.pending";

#[derive(Serialize)]
struct LegacyMemory {
    format: u8,
    projects: BTreeMap<String, Mapping>,
    facts: Vec<LegacyFact>,
}

#[derive(Serialize)]
struct Mapping {
    project: String,
    root: String,
}

#[derive(Serialize)]
struct LegacyFact {
    seq: i64,
    id: String,
    owner: String,
    text: String,
    pinned: bool,
}

pub(super) fn migrate(tx: &Transaction<'_>, state: &Path, default_enabled: bool) -> Result<()> {
    let mut backup = LegacyMemory {
        format: 1,
        projects: BTreeMap::new(),
        facts: vec![],
    };
    {
        let mut facts = tx.prepare(
            "SELECT f.seq,f.id,f.owner,f.body,f.pinned,b.project,b.root,c.id
             FROM bot_facts f LEFT JOIN workspace_bots b ON b.conversation=f.owner
             LEFT JOIN conversations c ON c.id=b.conversation AND c.deleted=0 AND c.saved=1
             ORDER BY f.seq",
        )?;
        let mut rows = facts.query([])?;
        while let Some(row) = rows.next()? {
            let fact = LegacyFact {
                seq: row.get(0)?,
                id: row.get::<_, RecordId>(1)?.as_str().to_owned(),
                owner: row.get::<_, ConversationId>(2)?.as_str().to_owned(),
                text: row.get(3)?,
                pinned: match row.get::<_, i64>(4)? {
                    0 => false,
                    1 => true,
                    _ => return Err(INVALID),
                },
            };
            let project: Option<String> = row.get(5)?;
            let project = project.ok_or(INVALID)?;
            let path = project
                .strip_prefix("git:")
                .or_else(|| project.strip_prefix("dir:"))
                .ok_or(INVALID)?;
            if !Path::new(path).is_absolute()
                || row.get::<_, Option<String>>(7)?.as_deref() != Some(&fact.owner)
            {
                return Err(INVALID);
            }
            backup
                .projects
                .entry(fact.owner.clone())
                .or_insert(Mapping {
                    project,
                    root: row.get(6)?,
                });
            backup.facts.push(fact);
        }
    }
    if !backup.facts.is_empty() {
        backup.persist(state)?;
    }
    tx.execute_batch(include_str!("project_memory.sql"))?;
    tx.execute(
        "INSERT INTO project_memory_defaults VALUES(1,?)",
        [default_enabled],
    )?;
    let inserted = tx.execute(
        "INSERT INTO project_facts(seq,id,project,body,pinned)
         SELECT f.seq,f.id,b.project,f.body,f.pinned FROM bot_facts f JOIN workspace_bots b ON b.conversation=f.owner",
        [],
    )?;
    let mismatch = tx.query_row(
        "SELECT EXISTS (
             SELECT f.seq,f.id,b.project,f.body,f.pinned FROM bot_facts f JOIN workspace_bots b ON b.conversation=f.owner
             EXCEPT SELECT seq,id,project,body,pinned FROM project_facts
         )",
        [], |r| r.get::<_, bool>(0),
    )?;
    if inserted != backup.facts.len() || mismatch {
        return Err(INVALID);
    }
    tx.execute_batch("DROP TABLE bot_facts")?;
    Ok(())
}

#[cfg(not(windows))]
fn publish(temp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(windows)]
fn publish(temp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let temp = temp.into_temp_path();
    let from: Vec<_> = temp.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the two UTF-16 paths are NUL-terminated and remain valid for the call.
    if unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

impl LegacyMemory {
    fn persist(&self, state: &Path) -> Result<()> {
        let directory = state.join(DIRECTORY);
        root::private_directory(&directory, true)?;
        let path = directory.join(BACKUP);
        let staging = directory.join(STAGING);
        if root::check_if_exists(&staging, false)? {
            fs::remove_file(&staging)?;
        }
        let bytes = serde_json::to_vec(self)?;
        let matches = |path: &Path| -> Result<bool> {
            Ok(root::check_if_exists(path, false)?
                && fs::metadata(path)?.len() == bytes.len() as u64
                && fs::read(path)? == bytes)
        };
        if !matches(&path)? {
            let mut tmp = tempfile::Builder::new()
                .prefix(STAGING)
                .rand_bytes(0)
                .tempfile_in(&directory)?;
            tmp.write_all(&bytes)?;
            tmp.as_file().sync_all()?;
            if !matches(tmp.path())? {
                return Err(INVALID);
            }
            publish(tmp, &path)?;
        }
        fs::OpenOptions::new().write(true).open(&path)?.sync_all()?;
        root::sync_parent(&path)?;
        Ok(())
    }
}
