#![deny(clippy::significant_drop_in_scrutinee)]

mod composer_artifacts;
mod dsh;
mod effects;
mod file_opener;
mod frontend_config;
mod path_completion;
mod resume_picker;
mod shared_frontend;
mod shell_runner;
mod startup_model;
mod task_view;
mod transcript;
mod transcript_images;

use anyhow::{bail, Context};
use e_agent::storage::{ArtifactId, ConversationId, Inspection, TaskId};
use e_runtime::BackendId;

const HELP: &str = "e [--state-dir <path>] [--agent pi|dsh|codex|antigravity|claude|cursor] [native options]\n\n\
    Pi (default): --cwd <dir>, --approve | --no-approve, --pi <absolute path>\n\
    DSH:         --url <ws-url>\n\
    Codex:       --cwd <dir>, --executable <absolute path>\n\
    Antigravity: --cwd <dir>, --executable <absolute path> (requires installed agy; live ACP unverified)\n\
    Claude Code: e claude [--cwd <dir>] [--executable <absolute path>] (requires native CLI)\n\
    Cursor:      e cursor [--cwd <dir>] [--executable <absolute path>] (requires official Cursor Agent CLI)\n\n\
    Interactive sessions require a compatible local e-server; install both binaries together.\n\
    DSH currently supports one prompt attempt per live conversation; settlement is unconfirmed.\n\
    --state-dir <absolute path>  Override the private application storage root\n\n\
    Scratch workspace: e [--state-dir <path>] new [--agent <backend>] [native options except --cwd]\n\n\
    List recent conversations (offline): e [--state-dir <path>] resume\n\
    Open an e conversation: e [--state-dir <path>] resume <e-id>\n\
                            e [--state-dir <path>] --resume|-r <e-id>\n\n\
    History: e [--state-dir <path>] history list [after-id]\n\
             e [--state-dir <path>] history read|index|guidance|pending|pastes <conversation-id>\n\
             e [--state-dir <path>] history paste <conversation-id> <artifact-id>\n\
             e [--state-dir <path>] history tasks <conversation-id> [after-task-id]\n\n\
    Maintenance: e dsh setup | e dsh clean";

fn main() -> anyhow::Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--internal-file-opener-pane")
    {
        return file_opener::run_pane_helper();
    }
    let _diagnostics =
        e_runtime::session_diagnostics::start(e_runtime::session_diagnostics::Process::Terminal);
    // Nested frontend reducers and render state need more than the Windows
    // process entry thread's default stack, particularly in debug builds.
    std::thread::Builder::new()
        .name("eagent-main".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(run)?
        .join()
        .map_err(|_| anyhow::anyhow!("application thread panicked"))?
}

#[tokio::main]
async fn run() -> anyhow::Result<()> {
    e_agent::storage::initialize_environment()?;
    let mut args = std::env::args().skip(1).peekable();
    let state_dir = if args.peek().is_some_and(|arg| arg == "--state-dir") {
        args.next();
        Some(std::path::PathBuf::from(
            args.next()
                .context("--state-dir requires an absolute path")?,
        ))
    } else {
        None
    };
    if args
        .peek()
        .is_some_and(|arg| matches!(arg.as_str(), "resume" | "--resume" | "-r"))
    {
        let verb = args.next().unwrap();
        let Some(id) = args.next() else {
            if verb != "resume" {
                bail!("{verb} requires an e conversation ID");
            }
            for item in Inspection::new(state_dir).recent().await? {
                println!("{}", serde_json::to_string(&item)?);
            }
            return Ok(());
        };
        if args.next().is_some() {
            bail!("resume accepts only an e conversation ID");
        }
        return shared_frontend::resume(ConversationId::parse(&id)?, state_dir).await;
    }
    if args.peek().is_some_and(|arg| arg == "history") {
        args.next();
        let args: Vec<_> = args.collect();
        let inspection = Inspection::new(state_dir.clone());
        return match args.as_slice() {
            [command] if command == "list" => transcript::list(&inspection, None).await,
            [command, id] if command == "list" => transcript::list(&inspection, Some(ConversationId::parse(id)?)).await,
            [command, id] if command == "read" => transcript::read(&inspection, ConversationId::parse(id)?).await,
            [command, id] if command == "index" || command == "guidance" => {
                transcript::index(state_dir, ConversationId::parse(id)?, command == "guidance").await
            }
            [command, id] if command == "pending" => {
                transcript::pending(&inspection, ConversationId::parse(id)?).await
            }
            [command, id] if command == "pastes" => {
                transcript::pastes(&inspection, ConversationId::parse(id)?).await
            }
            [command, id, artifact] if command == "paste" => {
                transcript::paste(&inspection, ConversationId::parse(id)?, ArtifactId::parse(artifact)?).await
            }
            [command, id] | [command, id, _] if command == "tasks" => {
                let after = args.get(2).map(|id| TaskId::parse(id)).transpose()?;
                for task in inspection.tasks(ConversationId::parse(id)?, after).await? {
                    println!("{}", serde_json::to_string(&task)?);
                }
                Ok(())
            }
            _ => bail!("expected `history list [after-id]`, `history read|index|guidance|pending|pastes <conversation-id>`, `history paste <conversation-id> <artifact-id>`, or `history tasks <conversation-id> [after-task-id]`"),
        };
    }
    if args.peek().is_some_and(|value| value == "dsh") {
        if state_dir.is_some() {
            bail!("--state-dir does not apply to DSH maintenance");
        }
        args.next();
        return dsh::maintenance(args);
    }
    let scratch = args.peek().is_some_and(|arg| arg == "new");
    if scratch {
        args.next();
    }
    let mut agent = if matches!(args.peek().map(String::as_str), Some("claude" | "cursor")) {
        args.next()
    } else {
        None
    };
    let mut native = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--agent" {
            if agent.is_some() {
                bail!("--agent may only be supplied once");
            }
            agent = Some(args.next().context("--agent requires a backend")?);
        } else {
            native.push(arg);
        }
    }
    let backend = agent
        .as_deref()
        .map(|agent| {
            BackendId::from_name(agent)
                .with_context(|| format!("unknown backend `{agent}`\n\n{HELP}"))
        })
        .transpose()?;
    match native.as_slice() {
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!("{} {}", env!("CARGO_BIN_NAME"), env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    shared_frontend::fresh(backend, native, state_dir, scratch).await
}
