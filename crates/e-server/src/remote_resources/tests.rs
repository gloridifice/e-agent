use super::*;
use crate::storage::{ConversationId, Store};
use e_runtime::{
    agent::{ActivityState, ToolCapability},
    remote_resources::{Upload, UploadKind},
    tool_data::ToolPreviewSecondary,
};
use e_runtime::{tool_data::ToolPreviewPrimary, tool_observation::PROTECTED_DETAIL};
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
    workspace: PathBuf,
    db: Store,
    chat: Conversation,
}

impl Fixture {
    async fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let workspace = root.path().join("workspace");
        fs::create_dir(&workspace)?;
        let db = Store::open(Some(root.path().join("private"))).await?;
        let chat = db
            .create(
                ConversationId::random()?,
                workspace.clone(),
                "Active".into(),
            )
            .await?;
        Ok(Self {
            root,
            workspace,
            db,
            chat,
        })
    }

    async fn other(&self) -> Result<ConversationResources> {
        let other = self
            .db
            .create(
                ConversationId::random()?,
                self.workspace.clone(),
                "Other".into(),
            )
            .await?;
        ConversationResources::open(&other).await
    }
}

#[tokio::test]
async fn image_is_scoped_deduplicated_and_replayed_after_source_replacement() -> Result<()> {
    let f = Fixture::new().await?;
    let store = ConversationResources::open(&f.chat).await?;
    let other = f.other().await?;
    let image = DynamicImage::new_rgb8(512, 64);
    let path = f.workspace.join("photo.png");
    image.save(&path)?;
    let saved = store.publish_image("record:1", path.clone()).await?;
    let Publication::Image { full, thumbnail } = saved else {
        panic!()
    };
    assert_eq!(
        store.publish_image("record:2", "photo.png".into()).await?,
        saved
    );
    assert_eq!(
        image::load_from_memory(&store.read(thumbnail.key).await?)?.width(),
        256
    );
    let mut stale = full.key;
    stale.sha256[0] ^= 1;
    assert!(store.read(stale).await.is_err());
    assert!(other.read(full.key).await.is_err());
    drop(store);
    fs::write(&path, b"not an image")?;
    let reopened = ConversationResources::open(&f.chat).await?;
    assert_eq!(
        reopened.publish_image("record:1", path.clone()).await?,
        saved
    );
    assert_eq!(
        image::load_from_memory(&reopened.read(full.key).await?)?.width(),
        512
    );
    assert!(reopened
        .publish_image("record:3", path.clone())
        .await
        .is_err());
    fs::File::create(&path)?.set_len(MAX_RESOURCE_BYTES + 1)?;
    assert!(reopened
        .publish_image("record:3", path.clone())
        .await
        .is_err());
    DynamicImage::new_luma8(8193, 1).save(&path)?;
    assert!(reopened
        .publish_image("record:3", path.clone())
        .await
        .is_err());
    let outside = f.root.path().join("outside");
    fs::create_dir(&outside)?;
    image.save(outside.join("image.png"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, f.workspace.join("linked"))?;
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J", "linked", "..\\outside"])
        .current_dir(&f.workspace)
        .output()?
        .status
        .success());
    assert!(f.workspace.join("linked/image.png").is_file());
    for escaped in ["linked/image.png", "../outside/image.png"] {
        assert!(reopened
            .publish_image("record:3", escaped.into())
            .await
            .is_err());
    }
    let id = f.chat.id().clone();
    drop(f.chat);
    assert!(matches!(
        f.db.delete(id.clone()).await,
        Err(crate::storage::Error::Locked)
    ));
    drop(reopened);
    f.db.delete(id.clone()).await?;
    assert!(!f
        .db
        .root
        .join("remote-resources")
        .join(id.as_str())
        .exists());
    Ok(())
}

#[tokio::test]
async fn preview_drops_private_output_and_rejects_protected_or_raw_calls() -> Result<()> {
    let f = Fixture::new().await?;
    let store = ConversationResources::open(&f.chat).await?;
    let mut tool = ToolActivity {
        id: "call".into(),
        label: "read".into(),
        summary: String::new(),
        metadata: None,
        state: ActivityState::Success,
        capability: ToolCapability::Generic,
        reference: None,
        items: Vec::new(),
        preview: Some(ToolPreview {
            name: "read".into(),
            primary: ToolPreviewPrimary::Location {
                path: "sample.txt".into(),
                lines: None,
            },
            secondary: Some(ToolPreviewSecondary::Terminal {
                output: "private content".into(),
                truncated: false,
            }),
        }),
    };
    let Publication::Preview(resource) = store.publish_preview("a", &tool).await? else {
        panic!()
    };
    let bytes = store.read(resource.key).await?;
    let json = std::str::from_utf8(&bytes)?;
    assert!(json.contains("sample.txt") && !json.contains("private content"));
    tool.label.push_str(PROTECTED_DETAIL);
    assert!(store.publish_preview("b", &tool).await.is_err());
    tool.label = "read".into();
    tool.preview.as_mut().unwrap().primary = ToolPreviewPrimary::Json {
        source: "{}".into(),
        truncated: false,
    };
    assert!(store.publish_preview("c", &tool).await.is_err());
    Ok(())
}

#[tokio::test]
async fn uploads_require_verified_stream_and_same_owner_and_follow_admission() -> Result<()> {
    let f = Fixture::new().await?;
    let store = ConversationResources::open(&f.chat).await?;
    let other = f.other().await?;
    let data = &b"abc"[..];
    let upload = Upload {
        index: 17,
        kind: UploadKind::Text,
        length: 3,
        sha256: Sha256::digest(data).into(),
    };
    for invalid in [&b"ab"[..], b"abcd", b"abc!", b"bad"] {
        assert!(store.stage(upload, invalid).await.is_err());
    }
    assert!(store
        .stage(
            Upload {
                kind: UploadKind::Image,
                ..upload
            },
            data
        )
        .await
        .is_err());
    let wrong = store.stage(upload, data).await?;
    assert!(other.prepare(String::new(), vec![wrong]).await.is_err());
    let attached_path = |message: &str| -> Result<PathBuf> {
        Ok(serde_json::from_str(
            message.strip_prefix("Attachments:\n[#17] ").unwrap(),
        )?)
    };
    let file = store.stage(upload, data).await?;
    let abandoned = store.prepare(String::new(), vec![file]).await?;
    let path = attached_path(abandoned.message())?;
    assert!(path.is_absolute() && path.starts_with(&f.db.root));
    assert_eq!(fs::read(&path)?, data);
    drop(abandoned);
    assert!(!path.exists());

    let file = store.stage(upload, data).await?;
    let message = store
        .prepare(String::new(), vec![file])
        .await?
        .accept()
        .await?;
    let accepted = attached_path(&message)?;
    // A killed process cannot run the pending upload's destructor.
    fs::write(&path, data)?;
    assert!(ConversationResources::open(&f.chat).await.is_err());
    assert!(path.exists());
    drop(store);
    let _reopened = ConversationResources::open(&f.chat).await?;
    assert!(!path.exists());
    assert_eq!(fs::read(accepted)?, data);
    Ok(())
}
