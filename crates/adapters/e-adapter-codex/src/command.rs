use e_runtime::tool_observation::{Shell, ToolCall};

pub(super) fn call(shell: Shell, raw: Option<&str>, cwd: Option<&str>) -> ToolCall {
    if let Some((inferred, script)) = raw.and_then(unwrap_shell) {
        if shell == Shell::Unknown || shell == inferred {
            return ToolCall::command(inferred, Some(&script), cwd);
        }
    }
    ToolCall::command(shell, raw, cwd)
}

fn unwrap_shell(raw: &str) -> Option<(Shell, String)> {
    // Codex shlex-joins argv even on Windows. Decode only that outer layer.
    if raw.len() > 32 * 1024 {
        return None;
    }
    let mut args = shlex::Shlex::new(raw);
    let shell = Shell::explicit(Some(&args.next()?));
    let mut flag = args.next()?;
    let valid = match shell {
        Shell::Pwsh | Shell::PowerShell => {
            while flag.eq_ignore_ascii_case("-NoProfile") || flag.eq_ignore_ascii_case("-NoLogo") {
                flag = args.next()?;
            }
            flag.eq_ignore_ascii_case("-Command") || flag.eq_ignore_ascii_case("-c")
        }
        Shell::Bash | Shell::Zsh | Shell::Sh => matches!(flag.as_str(), "-c" | "-lc"),
        Shell::Cmd => flag.eq_ignore_ascii_case("/c"),
        _ => false,
    };
    if !valid {
        return None;
    }
    let mut script = args.next()?;
    if args.next().is_some() || args.had_error {
        return None;
    }
    // Shlex alone also accepts attached shell operators and drops trailing comments.
    let raw = raw.trim_end();
    let ends_with_arg = |arg: &str| {
        raw.strip_suffix(arg)
            .is_some_and(|s| s.ends_with(char::is_whitespace))
    };
    if !ends_with_arg(&shlex::try_quote(&script).ok()?)
        && !ends_with_arg(&format!("'{script}'"))
        && !ends_with_arg(&format!("\"{script}\""))
    {
        return None;
    }
    const CODEX_UTF8_PREFIX: &str =
        "try { [Console]::OutputEncoding=[System.Text.Encoding]::UTF8 } catch {}\n";
    if matches!(shell, Shell::Pwsh | Shell::PowerShell) && script.starts_with(CODEX_UTF8_PREFIX) {
        script.drain(..CODEX_UTF8_PREFIX.len());
    }
    (!script.trim().is_empty()).then_some((shell, script))
}
