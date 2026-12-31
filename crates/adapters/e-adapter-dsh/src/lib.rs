//! DeepSeek Harness ACP over child-process stdio.

mod acp;
pub use acp::{
    configured_executable, locate_executable, open_dispatch, open_shared_dispatch, MAX_TEXT,
};
mod catalog;
pub mod continuation;
mod discovery;
pub use discovery::discover_models;

fn native_home(cwd: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::{env, path::Path};

    let configured = match env::var("DSH_HOME") {
        Ok(value) if !value.trim().is_empty() => Some(value),
        Ok(_) | Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => return None,
    };
    let user = || {
        env::home_dir()
            .filter(|dir| dir.is_absolute())
            .or_else(|| directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_owned()))
    };
    match configured.as_deref() {
        None => Some(user()?.join(".dsh")),
        Some("~") => user(),
        Some(value) => {
            if let Some(rest) = value
                .strip_prefix("~/")
                .or_else(|| value.strip_prefix("~\\"))
            {
                let rest = Path::new(
                    rest.trim_start_matches(|c| c == '/' || (cfg!(windows) && c == '\\')),
                );
                return (!rest.has_root()
                    && !matches!(
                        rest.components().next(),
                        Some(std::path::Component::Prefix(_))
                    ))
                .then(|| user().map(|home| home.join(rest)))
                .flatten();
            }
            let path = Path::new(value);
            if path.is_absolute() {
                Some(path.to_owned())
            } else if !path.has_root()
                && !matches!(
                    path.components().next(),
                    Some(std::path::Component::Prefix(_))
                )
                && cwd.is_absolute()
            {
                Some(cwd.join(path))
            } else {
                None
            }
        }
    }
}

pub const PERMISSION_HANDLER: &dyn e_agent_adapter::permission::Handler =
    &e_agent_acp::permission::Acp;
