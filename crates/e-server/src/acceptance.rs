//! Per-process admission budget for the opt-in desktop acceptance build.
mod models;
pub use models::inspect_session;

use anyhow::{ensure, Context, Result};
use e_runtime::{shared_session::Route, BackendId};
use serde::Deserialize;
use serde_json::json;
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub sends: Vec<Route>,
    children: Vec<Route>,
    sessions: Vec<Route>,
    commands: Vec<(String, u64)>,
}

impl Policy {
    pub fn load() -> Result<Self> {
        let p: Self = serde_json::from_str(&std::env::var("EAGENT_ACCEPTANCE")?)?;
        ensure!(
            (1..=8).contains(&p.sends.len())
                && p.children.len() <= 2
                && p.sessions.len() <= 1
                && p.commands.len() <= 1,
            "invalid case budget"
        );
        for route in p.sends.iter().chain(&p.children).chain(&p.sessions) {
            ensure!(
                route.model.is_some() || route.backend == BackendId::Dsh,
                "expected an exact route or DSH native default"
            );
        }
        Ok(p)
    }

    fn take<T: PartialEq>(remaining: &mut Vec<T>, target: &T) -> Result<()> {
        let index = remaining
            .iter()
            .position(|v| v == target)
            .context("outside acceptance plan or exhausted budget")?;
        remaining.remove(index);
        Ok(())
    }
}

struct Case {
    workspace: PathBuf,
    policy: Policy,
    audit: File,
}
static CASE: OnceLock<Mutex<Case>> = OnceLock::new();

#[cfg(all(windows, debug_assertions))]
pub(crate) fn initialize(state: &Path) -> Result<()> {
    if std::env::var_os("EAGENT_ACCEPTANCE").is_none() {
        return Ok(());
    }
    let root = state.parent().context("missing test root")?;
    let mut policy = Policy::load()?;
    let audit = if std::env::var("EAGENT_ACCEPTANCE_REOPEN").as_deref() == Ok("1") {
        ensure!(
            std::env::var("EAGENT_ACCEPTANCE_MODE").as_deref() == Ok("offline")
                && root.join("admissions.jsonl").is_file(),
            "expected a previously exercised offline case"
        );
        policy.sends.clear();
        policy.children.clear();
        policy.sessions.clear();
        policy.commands.clear();
        File::create_new(root.join("admissions-reopen.jsonl"))?
    } else {
        File::create_new(root.join("admissions.jsonl"))?
    };
    let case = Case {
        workspace: root.join("work").canonicalize()?,
        policy,
        audit,
    };
    CASE.set(Mutex::new(case))
        .map_err(|_| anyhow::anyhow!("duplicate test service"))
}

pub(crate) fn active() -> bool {
    CASE.get().is_some()
}

fn authorize(kind: &str, check: impl FnOnce(&mut Policy, &Path) -> Result<()>) -> Result<()> {
    if let Some(case) = CASE.get() {
        let mut case = case.lock().expect("acceptance budget");
        let Case {
            policy,
            workspace,
            audit,
        } = &mut *case;
        let result = check(policy, workspace);
        writeln!(audit, "{}", json!({"kind":kind, "allowed": result.is_ok()}))?;
        result?;
    }
    Ok(())
}

pub(crate) fn send(route: &Route) -> Result<()> {
    authorize("send", |p, _| Policy::take(&mut p.sends, route))
}

pub(crate) fn child(cwd: &Path, route: Route) -> Result<()> {
    authorize("child", |p, workspace| {
        ensure!(cwd.canonicalize()? == workspace, "outside test workspace");
        Policy::take(&mut p.children, &route)
    })
}

pub(crate) fn session(cwd: &Path, route: &Route) -> Result<()> {
    authorize("session", |p, workspace| {
        ensure!(cwd.canonicalize()? == workspace, "outside test workspace");
        Policy::take(&mut p.sessions, route)
    })
}

pub(crate) fn command(cwd: &Path, command: &str, timeout: u64) -> Result<()> {
    authorize("command", |p, workspace| {
        ensure!(cwd == workspace, "outside test workspace");
        Policy::take(&mut p.commands, &(command.to_owned(), timeout))
    })
}

pub(crate) fn tool(action: &crate::delegation::Action) -> Option<&'static str> {
    use crate::delegation::Action::*;
    Some(match action {
        Capabilities => "e_capabilities",
        HistorySearch(_) => "e_history_search",
        HistoryRead(_) => "e_history_read",
        Status { .. } => "e_task_status",
        Cancel { .. } => "e_task_cancel",
        CommandStatus { .. } => "e_command_status",
        CommandCancel { .. } => "e_command_cancel",
        _ => return None,
    })
}

pub(crate) fn observed(tool: &str) -> Result<()> {
    authorize(tool, |_, _| Ok(()))
}

#[test]
fn unplanned_routes_and_commands_never_borrow_another_launch() {
    let route = |model: &str| -> Route {
        serde_json::from_value(json!({"backend":"pi","model":{"provider":"local","model":model,"reasoning_effort":null}})).unwrap()
    };
    let mut launches = vec![route("approved")];
    assert!(Policy::take(&mut launches, &route("other")).is_err());
    Policy::take(&mut launches, &route("approved")).unwrap();
    assert!(Policy::take(&mut launches, &route("approved")).is_err());
    let mut commands = vec![("printf QA", 15)];
    assert!(Policy::take(&mut commands, &("printf QA", 20)).is_err());
    assert!(Policy::take(&mut commands, &("printf OTHER", 15)).is_err());
    Policy::take(&mut commands, &("printf QA", 15)).unwrap();
    assert!(Policy::take(&mut commands, &("printf QA", 15)).is_err());
}
