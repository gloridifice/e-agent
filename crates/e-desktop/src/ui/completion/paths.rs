use super::query::rank;
use crate::port::Suggestion;
use ignore::WalkBuilder;
use std::{
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) struct Request {
    pub id: u64,
    pub cwd: PathBuf,
    pub needle: String,
}

#[derive(Default)]
pub(super) struct Index {
    scope: Option<(PathBuf, bool, Instant)>,
    entries: Vec<String>,
}

impl Index {
    pub fn search(&mut self, request: &Request) -> Vec<Suggestion> {
        let root = &request.cwd;
        let needle = &request.needle;
        if root.as_os_str().is_empty()
            || Path::new(needle).components().any(|c| match c {
                Component::Normal(name) => name.eq_ignore_ascii_case(".git"),
                Component::CurDir => false,
                _ => true,
            })
        {
            return vec![];
        }
        let recursive = !needle.contains('/');
        let (prefix, fragment) = if recursive {
            (String::new(), needle.as_str())
        } else if root.join(needle).is_dir() {
            (format!("{}/", needle.trim_end_matches('/')), "")
        } else {
            let (parent, name) = needle.rsplit_once('/').unwrap();
            (format!("{parent}/"), name)
        };
        let directory = root.join(&prefix);
        if !recursive {
            let (Ok(scope), Ok(target)) = (root.canonicalize(), directory.canonicalize()) else {
                return vec![];
            };
            if !target.starts_with(scope) {
                return vec![];
            }
        }
        if !self.scope.as_ref().is_some_and(|(path, deep, at)| {
            *path == directory && *deep == recursive && at.elapsed() < Duration::from_secs(5)
        }) {
            self.entries = scan(&directory, recursive);
            self.scope = Some((directory, recursive, Instant::now()));
        }
        let needle = fragment.to_lowercase();
        let mut matches: Vec<_> = self
            .entries
            .iter()
            .filter_map(|path| {
                let lower = path.to_lowercase();
                let score = if recursive {
                    rank(lower.rsplit('/').next()?, &needle)
                        .or_else(|| rank(&lower, &needle).map(|s| s + 4))?
                } else if lower.contains(&needle) {
                    u8::from(!path.ends_with('/'))
                } else {
                    return None;
                };
                Some((score, path))
            })
            .collect();
        if matches.len() > 100 {
            matches.select_nth_unstable(100);
            matches.truncate(100);
        }
        matches.sort_unstable();
        matches
            .into_iter()
            .map(|(_, path)| Suggestion {
                value: format!("{prefix}{path}"),
                description: String::new(),
                skill: false,
            })
            .collect()
    }
}

fn scan(directory: &Path, recursive: bool) -> Vec<String> {
    let mut walk = WalkBuilder::new(directory);
    walk.hidden(false)
        .require_git(false)
        .max_depth(Some(if recursive { 48 } else { 1 }))
        .filter_entry(|e| !e.file_name().eq_ignore_ascii_case(".git"));
    walk.build()
        .take(if recursive { 50_000 } else { 4097 })
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let kind = entry.file_type()?;
            if entry.depth() == 0 || !(kind.is_file() || !recursive && kind.is_dir()) {
                return None;
            }
            let mut path = entry
                .path()
                .strip_prefix(directory)
                .ok()?
                .to_str()?
                .replace('\\', "/");
            if path.contains(['"', '\u{2028}', '\u{2029}']) || path.contains(char::is_control) {
                return None;
            }
            if kind.is_dir() {
                path.push('/');
            }
            Some(path)
        })
        .collect()
}
