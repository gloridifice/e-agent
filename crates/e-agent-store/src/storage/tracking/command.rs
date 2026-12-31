use std::path::{Path, PathBuf};

use super::Change;

#[derive(Default)]
pub(super) struct Targets {
    pub paths: Vec<PathBuf>,
    pub dynamic: bool,
}

pub(super) fn parse(command: &str, cwd: &Path) -> Option<Change> {
    if !command.contains("worktree") {
        return None;
    }
    parse_script(command.trim(), cwd, true)
}

// Only a direct invocation can establish creation without a registration diff.
fn parse_script(command: &str, cwd: &Path, allow_shell: bool) -> Option<Change> {
    let (clauses, simple) = clauses(command);
    let single = simple && clauses.len() == 1;
    let mut targets = Targets::default();
    let mut changed_dir = false;
    let mut refresh = false;
    for clause in &clauses {
        let mut args = clause.iter().map(String::as_str).peekable();
        let mut assigned = false;
        while args.peek().is_some_and(|arg| arg.contains('=')) {
            args.next();
            assigned = true;
        }
        let Some(program) = args.next() else { continue };
        let name = program.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
        match name.trim_end_matches(".exe") {
            "cd" | "pushd" | "popd" | "set-location" => {
                changed_dir = true;
                continue;
            }
            "git" => (),
            "bash" | "sh" | "zsh" | "pwsh" | "powershell" | "cmd"
                if allow_shell && clauses.len() == 1 =>
            {
                let script = args.next_back()?;
                let flag = args.next_back()?.to_ascii_lowercase();
                if matches!(flag.as_str(), "-c" | "-lc" | "-command" | "/c")
                    && args.all(|a| {
                        matches!(
                            a.to_ascii_lowercase().as_str(),
                            "-noprofile" | "-noninteractive" | "-nologo" | "/d" | "/s"
                        )
                    })
                {
                    return parse_script(script.trim(), cwd, false);
                }
                continue;
            }
            _ => continue,
        }
        let Some(change) = git(args, cwd) else {
            continue;
        };
        if single && !assigned {
            return Some(change);
        }
        refresh = true;
        if let Change::Add(path) = change {
            let text = path.strip_prefix(cwd).unwrap_or(&path).to_string_lossy();
            if changed_dir || text.contains(['$', '`', '%', '!']) {
                targets.dynamic = true;
            } else if !text.starts_with('~') && !text.contains(['*', '?', '[', ']', '{', '}']) {
                targets.paths.push(path);
            }
        }
    }
    if !targets.paths.is_empty() || targets.dynamic {
        Some(Change::Batch(targets))
    } else {
        refresh.then_some(Change::Refresh)
    }
}

// Keep quoted arguments intact and ignore comments and here-document bodies.
// Shell operators separate possible invocations; we don't evaluate control flow.
fn clauses(command: &str) -> (Vec<Vec<String>>, bool) {
    let mut simple = !command.contains(['$', '`', '%', '!']);
    let mut clauses = Vec::new();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut here = None;
    for line in command.lines() {
        if let Some(delimiter) = &here {
            if line.trim_start_matches('\t') == delimiter {
                here = None;
            }
            continue;
        }
        let mut chars = line.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\\'
                && quote != Some('\'')
                && chars.peek().is_some_and(|c| " \"';&|".contains(*c))
            {
                word.push(chars.next().unwrap());
            } else if let Some(q) = quote {
                if ch == q {
                    quote = None;
                } else {
                    word.push(ch);
                }
            } else if matches!(ch, '\'' | '"') {
                quote = Some(ch);
            } else if ch == '#' && word.is_empty() {
                simple = false;
                break;
            } else if ch == '<' && chars.peek() == Some(&'<') {
                simple = false;
                chars.next();
                let delimiter: String = chars
                    .by_ref()
                    .skip_while(|c| matches!(c, ' ' | '\t' | '-'))
                    .take_while(|c| !c.is_whitespace() && !";&|".contains(*c))
                    .collect();
                here = Some(delimiter.trim_matches(['\'', '"']).to_owned());
            } else if ch.is_whitespace() || ";&|()<>".contains(ch) {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                if !ch.is_whitespace() {
                    simple = false;
                    if !words.is_empty() {
                        clauses.push(std::mem::take(&mut words));
                    }
                }
            } else {
                simple &= !"*?[]{}~^".contains(ch);
                word.push(ch);
            }
        }
        if quote.is_some() {
            word.push('\n');
            continue;
        }
        if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if !words.is_empty() {
            clauses.push(std::mem::take(&mut words));
        }
    }
    (
        clauses,
        simple && quote.is_none() && !command.contains('\n'),
    )
}

fn git<'a>(mut args: impl Iterator<Item = &'a str>, cwd: &Path) -> Option<Change> {
    let mut dir = cwd.to_owned();
    loop {
        match args.next()? {
            "worktree" => break,
            "-C" => dir.push(args.next()?),
            "-c" => {
                args.next()?;
            }
            "--no-pager" | "--no-optional-locks" => continue,
            _ => return None,
        }
    }
    let verb = args.next()?;
    match verb {
        "prune" | "list" | "repair" => return Some(Change::Refresh),
        "add" | "move" | "remove" => (),
        _ => return None,
    }
    let target = loop {
        match args.next()? {
            "-b" | "-B" | "--reason" => {
                args.next()?;
            }
            "--" => break args.next()?,
            arg if arg.starts_with('-') => continue,
            path => break path,
        }
    };
    let path = dir.join(target);
    Some(match verb {
        "move" => Change::Move(path, dir.join(args.next()?)),
        "remove" => Change::Remove(path),
        _ => Change::Add(path),
    })
}
