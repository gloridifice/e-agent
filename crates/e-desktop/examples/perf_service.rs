//! Seed a fresh benchmark store, then run the product service without sending prompts.
use anyhow::{Context, Result, ensure};
use e_server::storage::{
    Binding, BindingId, ConversationId, Record, RecordContent, RecordId, RunId, Store,
};
use std::{path::Path, process::ExitCode};

fn main() -> Result<ExitCode> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        args.len() == 2 && args[0] == "--state-dir",
        "expected --state-dir DIR"
    );
    let root = Path::new(&args[1]);
    ensure!(root.is_absolute(), "expected an absolute path");
    std::fs::create_dir(root).context("benchmark requires a new state directory")?;
    tokio::runtime::Runtime::new()?.block_on(seed(root))?;
    println!("seeded");
    Ok(e_server::cli::main())
}

async fn seed(root: &Path) -> Result<()> {
    let store = Store::open(Some(root.to_owned())).await?;
    let chat = store
        .create(
            ConversationId::random()?,
            root.to_owned(),
            "History 20".into(),
        )
        .await?;
    let binding = BindingId::random()?;
    chat.add_binding(Binding {
        id: binding.clone(),
        agent_instance: "codex".into(),
        compatibility: "fixture".into(),
        native: None,
    })
    .await?;
    chat.activate(None, binding.clone(), RecordId::random()?)
        .await?;
    for i in 0..20 {
        chat.append(Record {
            id: RecordId::random()?,
            binding: binding.clone(),
            run: Some(RunId::random()?),
            native_item: None,
            content: RecordContent::User {
                text: format!("Benchmark message {i}"),
            },
            attachments: Vec::new(),
        })
        .await?;
    }
    Ok(())
}
