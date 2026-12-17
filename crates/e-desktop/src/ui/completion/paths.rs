use super::{Source, Suggestion, suggestion::rank};
use ignore::{IncrementalIgnore, WalkBuilder};
use std::{
    collections::{BinaryHeap, VecDeque},
    fs, io,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const VISIBLE_LIMIT: usize = 100;
const VISIT_LIMIT: usize = 250_000;

pub(super) struct Request {
    pub id: u64,
    pub cwd: PathBuf,
    pub needle: String,
}

pub(super) fn project_search(needle: &str) -> bool {
    !needle.is_empty() && !needle.contains('/')
}

#[derive(Clone, Copy)]
pub(super) enum Work {
    Scan,
    Filter,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Forbidden,
    Missing,
    Unreadable,
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Self::Missing,
            _ => Self::Unreadable,
        }
    }
}

#[derive(Debug)]
pub(super) struct Matches {
    pub rows: Vec<Suggestion>,
    pub total: usize,
    pub partial: bool,
}

#[derive(Default)]
pub(super) struct Index {
    projects: VecDeque<Scope>,
    folders: VecDeque<Scope>,
}

struct Scope {
    directory: PathBuf,
    modified: Option<SystemTime>,
    scanned: Instant,
    entries: Vec<Entry>,
    partial: bool,
    previous: Option<(String, Vec<usize>)>,
}

struct Entry {
    path: Box<str>,
    lower: Box<str>,
    folder: bool,
    depth: usize,
}

fn safe_path(path: &Path) -> bool {
    path.components().all(|part| match part {
        Component::Normal(name) => !name.eq_ignore_ascii_case(".git"),
        Component::CurDir => true,
        _ => false,
    })
}

fn read_candidate(
    parent: &Path,
    item: fs::DirEntry,
    matcher: &mut IncrementalIgnore,
) -> io::Result<Option<(String, bool)>> {
    let kind = item.file_type()?;
    let name = item.file_name();
    if !(kind.is_file() || kind.is_dir()) || name.eq_ignore_ascii_case(".git") {
        return Ok(None);
    }
    let relative = parent.join(name);
    if matcher.matched(&relative, kind.is_dir()).is_ignore() {
        return Ok(None);
    }
    let Ok(path) = relative.into_os_string().into_string() else {
        return Ok(None);
    };
    if path.contains(['"', '\u{2028}', '\u{2029}'])
        || path.contains(char::is_control)
        || (!cfg!(windows) && path.contains('\\'))
    {
        return Ok(None);
    }
    Ok(Some((path, kind.is_dir())))
}

impl Index {
    pub fn search(
        &mut self,
        request: &Request,
        cancelled: impl Fn(Work) -> bool,
    ) -> Result<Option<Matches>, Failure> {
        let root = &request.cwd;
        let needle = &request.needle;
        if root.as_os_str().is_empty() {
            return Err(Failure::Missing);
        }
        if !safe_path(Path::new(needle)) {
            return Err(Failure::Forbidden);
        }
        if cancelled(Work::Filter) {
            return Ok(None);
        }
        let recursive = project_search(needle);
        let (prefix, fragment) = if let Some((parent, name)) = needle.rsplit_once('/') {
            if !name.is_empty() && root.join(needle).is_dir() {
                (format!("{needle}/"), "")
            } else {
                (format!("{parent}/"), name)
            }
        } else {
            (String::new(), needle.as_str())
        };
        let directory = root.join(&prefix);
        if !prefix.is_empty() {
            let target = directory.canonicalize()?;
            let base = root.canonicalize()?;
            if !target.strip_prefix(&base).is_ok_and(safe_path) {
                return Err(Failure::Forbidden);
            }
        }
        let metadata = directory.metadata()?;
        if !metadata.is_dir() {
            return Err(Failure::Missing);
        }
        let modified = metadata.modified().ok();
        let (cache, capacity, ttl) = if recursive {
            (&mut self.projects, 2, Duration::from_secs(30))
        } else {
            (&mut self.folders, 8, Duration::from_secs(5))
        };
        let cached = cache
            .iter()
            .position(|s| s.directory == directory)
            .and_then(|i| cache.remove(i))
            .filter(|s| s.modified == modified && s.scanned.elapsed() < ttl);
        let scope = match cached {
            Some(scope) => scope,
            None => {
                let Some(scope) = Scope::scan(directory, modified, recursive, VISIT_LIMIT, || {
                    cancelled(Work::Scan)
                })?
                else {
                    return Ok(None);
                };
                scope
            }
        };
        cache.push_front(scope);
        cache.truncate(capacity);
        Ok(
            cache[0].filter(&prefix, &fragment.to_lowercase(), recursive, || {
                cancelled(Work::Filter)
            }),
        )
    }
}

impl Scope {
    fn scan(
        directory: PathBuf,
        modified: Option<SystemTime>,
        recursive: bool,
        mut visits_left: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>, Failure> {
        // Walk::next can skip an entire ignored directory listing before yielding.
        let mut matcher = WalkBuilder::new(&directory)
            .hidden(false)
            .require_git(false)
            .build_matchers()
            .pop()
            .unwrap();
        let mut pending = vec![PathBuf::new()];
        let mut entries = Vec::new();
        let mut partial = false;
        let mut budget = if recursive { 24 } else { 2 } * 1024 * 1024;
        'walk: while let Some(parent) = pending.pop() {
            if cancelled() {
                return Ok(None);
            }
            let depth = parent.components().count() + 1;
            let children = match fs::read_dir(directory.join(&parent)) {
                Ok(children) => children,
                Err(error) if depth == 1 => return Err(error.into()),
                Err(_) => {
                    partial = true;
                    continue;
                }
            };
            for item in children {
                if cancelled() {
                    return Ok(None);
                }
                if visits_left == 0 {
                    partial = true;
                    break 'walk;
                }
                visits_left -= 1;
                let (path, folder) =
                    match item.and_then(|e| read_candidate(&parent, e, &mut matcher)) {
                        Ok(Some(candidate)) => candidate,
                        Ok(None) => continue,
                        Err(error) if !recursive => return Err(error.into()),
                        Err(_) => {
                            partial = true;
                            continue;
                        }
                    };
                if recursive && folder {
                    let cost = size_of::<PathBuf>() + path.len();
                    if cost > budget {
                        partial = true;
                        break 'walk;
                    }
                    budget -= cost;
                    if depth > 1 {
                        pending.push(path.into());
                        continue;
                    }
                    pending.push(PathBuf::from(&path));
                }
                let path = path.replace('\\', "/").into_boxed_str();
                let lower = path.to_lowercase().into_boxed_str();
                let cost = path.len() + lower.len() + size_of::<Entry>() + size_of::<usize>();
                if cost > budget {
                    partial = true;
                    break 'walk;
                }
                budget -= cost;
                entries.push(Entry {
                    path,
                    lower,
                    folder,
                    depth,
                });
            }
        }
        Ok(Some(Self {
            directory,
            modified,
            scanned: Instant::now(),
            entries,
            partial,
            previous: None,
        }))
    }

    fn filter(
        &mut self,
        prefix: &str,
        needle: &str,
        recursive: bool,
        cancelled: impl Fn() -> bool,
    ) -> Option<Matches> {
        let prior = self
            .previous
            .as_ref()
            .filter(|(query, _)| needle.starts_with(query));
        let count = prior.map_or(self.entries.len(), |(_, hits)| hits.len());
        let mut hits = Vec::new();
        let mut ranked = BinaryHeap::with_capacity(VISIBLE_LIMIT);
        for i in 0..count {
            if i % 128 == 0 && cancelled() {
                return None;
            }
            let index = prior.map_or(i, |(_, hits)| hits[i]);
            let entry = &self.entries[index];
            let lower = &entry.lower;
            let score = if recursive {
                let name = lower.rsplit('/').next().unwrap();
                rank(name, needle)
                    .or_else(|| rank(lower, needle).map(|s| s + 4))
                    .map(|rank| (rank, !entry.folder))
            } else {
                lower
                    .contains(needle)
                    .then(|| (u8::from(!entry.folder), !lower.starts_with(needle)))
            };
            if let Some(score) = score {
                hits.push(index);
                let candidate = (score, entry.depth, &entry.path, entry.folder);
                if ranked.len() < VISIBLE_LIMIT {
                    ranked.push(candidate);
                } else if ranked.peek().is_some_and(|worst| candidate < *worst) {
                    *ranked.peek_mut().unwrap() = candidate;
                }
            }
        }
        if cancelled() {
            return None;
        }
        // Narrow against all matching entries, never just the visible page.
        let total = hits.len();
        self.previous = Some((needle.to_owned(), hits));
        let rows = ranked
            .into_sorted_vec()
            .into_iter()
            .map(|(_, _, path, folder)| {
                if folder {
                    Suggestion::new(Source::Folder, format!("{prefix}{path}/"), "")
                } else {
                    Suggestion::new(Source::File, format!("{prefix}{path}"), "")
                }
            })
            .collect();
        Some(Matches {
            rows,
            total,
            partial: self.partial,
        })
    }
}

#[test]
fn traversal_reports_a_partial_index_even_when_visits_produce_no_matches() {
    let root = tempfile::tempdir().unwrap();
    let scan = |limit| {
        Scope::scan(root.path().to_owned(), None, true, limit, || false)
            .unwrap()
            .unwrap()
    };
    fs::create_dir_all(root.path().join("src/empty")).unwrap();
    fs::write(root.path().join(".gitignore"), "*.tmp\n").unwrap();
    fs::write(root.path().join("ignored.tmp"), "").unwrap();
    let limited = scan(3);
    assert!(limited.partial);
    let full = scan(4);
    assert!(!full.partial);
    assert_eq!(full.entries.len(), 2);
    assert_eq!(limited.entries.len(), full.entries.len());
}
