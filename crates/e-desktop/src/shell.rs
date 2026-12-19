use anyhow::{Result, bail, ensure};
use e_runtime::platform;
use serde::{Deserialize, Serialize};
use std::{ffi::OsString, path::PathBuf};
use yummy_gpui::kit::{
    component::input::{InputState, TextareaState},
    *,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShellKind {
    #[default]
    Auto,
    PowerShell,
    WindowsPowerShell,
    Cmd,
    GitBash,
    Wsl,
    Zsh,
    Bash,
    Fish,
    Sh,
    Custom,
}

impl ShellKind {
    #[cfg(unix)]
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Zsh,
        Self::Bash,
        Self::Fish,
        Self::Sh,
        Self::Custom,
    ];

    #[cfg(windows)]
    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::PowerShell,
        Self::WindowsPowerShell,
        Self::Cmd,
        Self::GitBash,
        Self::Wsl,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Self::Auto => tr("自动检测", "Auto detect"),
            Self::PowerShell => "PowerShell 7",
            Self::WindowsPowerShell => "Windows PowerShell",
            Self::Cmd => "CMD",
            Self::GitBash => "Git Bash",
            Self::Wsl => "WSL",
            Self::Zsh => "zsh",
            Self::Bash => "bash",
            Self::Fish => "fish",
            Self::Sh => "sh",
            Self::Custom => tr("自定义", "Custom"),
        }
    }

    #[cfg(unix)]
    fn executable(self) -> Option<(Self, PathBuf)> {
        match self {
            Self::Auto => Some((self, platform::default_shell().into())),
            Self::Zsh | Self::Bash | Self::Fish | Self::Sh => {
                platform::find_executable(self.label()).map(|path| (self, path))
            }
            _ => None,
        }
    }

    #[cfg(windows)]
    fn executable(self) -> Option<(Self, PathBuf)> {
        let from_env = |var: &str, suffix: &str| {
            std::env::var_os(var).map(|root| PathBuf::from(root).join(suffix))
        };
        let on_path = platform::find_executable;
        let candidates = match self {
            Self::PowerShell => vec![
                on_path("pwsh.exe"),
                from_env("ProgramFiles", "PowerShell/7/pwsh.exe"),
            ],
            Self::WindowsPowerShell => vec![
                from_env(
                    "SystemRoot",
                    "System32/WindowsPowerShell/v1.0/powershell.exe",
                ),
                on_path("powershell.exe"),
            ],
            Self::Cmd => vec![
                from_env("SystemRoot", "System32/cmd.exe"),
                on_path("cmd.exe"),
            ],
            Self::Wsl => vec![
                from_env("SystemRoot", "System32/wsl.exe"),
                on_path("wsl.exe"),
            ],
            Self::GitBash => vec![
                from_env("ProgramFiles", "Git/bin/bash.exe"),
                from_env("ProgramFiles(x86)", "Git/bin/bash.exe"),
                from_env("LOCALAPPDATA", "Programs/Git/bin/bash.exe"),
                on_path("git.exe")
                    .and_then(|git| git.parent()?.parent().map(|root| root.join("bin/bash.exe"))),
            ],
            Self::Auto => {
                return [Self::PowerShell, Self::WindowsPowerShell, Self::Cmd]
                    .into_iter()
                    .find_map(Self::executable);
            }
            _ => return None,
        };
        candidates
            .into_iter()
            .flatten()
            .find(|p| p.is_file())
            .map(|p| (self, p))
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    pub shell: ShellKind,
    pub executable: String,
    pub args: Vec<String>,
}

impl ShellConfig {
    pub fn command(&self) -> Result<(OsString, Vec<OsString>)> {
        if self.shell == ShellKind::Custom {
            ensure!(
                !self.executable.trim().is_empty(),
                "Enter a shell executable"
            );
            ensure!(
                !self.executable.contains('\0') && self.args.iter().all(|arg| !arg.contains('\0')),
                "Shell executable and arguments cannot contain NUL"
            );
            let program = self.executable.trim();
            #[cfg(unix)]
            let program = platform::find_executable(program)
                .ok_or_else(|| anyhow::anyhow!("Shell not found: {program}"))?;
            return Ok((
                program.into(),
                self.args.iter().map(OsString::from).collect(),
            ));
        }
        let Some((kind, program)) = self.shell.executable() else {
            bail!(
                "{}: {}",
                crate::i18n::tr("未找到 Shell", "Shell not found"),
                self.shell.label()
            );
        };
        let args = match kind {
            ShellKind::PowerShell | ShellKind::WindowsPowerShell => vec!["-NoLogo".into()],
            ShellKind::GitBash => vec!["--login".into(), "-i".into()],
            _ => vec![],
        };
        Ok((program.into_os_string(), args))
    }

    pub fn label(&self) -> String {
        if self.shell == ShellKind::Auto {
            crate::i18n::tr("终端", "Terminal").into()
        } else if self.shell == ShellKind::Custom && !self.executable.trim().is_empty() {
            PathBuf::from(self.executable.trim())
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            self.shell.label().into()
        }
    }
}

pub struct Editor {
    pub shell: ShellKind,
    pub executable: Entity<InputState>,
    pub args: Entity<TextareaState>,
}

impl Editor {
    pub fn new(config: ShellConfig, w: &mut Window, cx: &mut App) -> Self {
        Self {
            shell: if ShellKind::ALL.contains(&config.shell) {
                config.shell
            } else {
                ShellKind::Auto
            },
            executable: cx.new(|cx| InputState::new(w, cx).default_value(config.executable)),
            args: cx.new(|cx| {
                TextareaState::new(w, cx)
                    .auto_grow(3, 7)
                    .default_value(config.args.join("\n"))
            }),
        }
    }

    pub fn config(&self, cx: &App) -> ShellConfig {
        let args = self.args.read(cx).value();
        ShellConfig {
            shell: self.shell,
            executable: self.executable.read(cx).value().to_string(),
            args: if args.is_empty() {
                vec![]
            } else {
                args.split('\n')
                    .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
                    .collect()
            },
        }
    }
}
