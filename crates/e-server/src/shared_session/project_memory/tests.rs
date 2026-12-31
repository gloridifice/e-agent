use super::*;

#[tokio::test]
async fn project_memory_preference_publishes_only_saved_choices_and_revokes_old_authority(
) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("config.toml");
    std::fs::write(&path, "[agents]\ndisabled = ['future-agent']\n")?;
    let policy = Policy::new(Some(path.clone()), false);
    assert!(!policy.clone().request(Preference::Read).await?);
    let lock = crate::storage::ConfigEdit::begin(&path)?;
    assert!(policy
        .clone()
        .request(Preference::Save { enabled: true })
        .await
        .is_err());
    assert!(policy.authorization().is_none());
    drop(lock);
    assert!(
        policy
            .clone()
            .request(Preference::FinishSetup {
                enabled: true,
                agents: vec![(e_runtime::BackendId::Pi, false)]
            })
            .await?
    );
    let authorization = policy
        .authorization()
        .expect("a confirmed save publishes authority");
    let disk = std::fs::read_to_string(&path)?;
    assert!(disk.contains("future-agent") && disk.contains("pi"));
    assert!(Policy::new(Some(path.clone()), false)
        .authorization()
        .is_some());
    assert!(
        !policy
            .clone()
            .request(Preference::Save { enabled: false })
            .await?
    );
    assert!(Policy::new(Some(path), true).authorization().is_none());
    assert!(policy.authorization().is_none());
    assert!(
        policy
            .clone()
            .request(Preference::Save { enabled: true })
            .await?
    );
    assert_ne!(policy.authorization(), Some(authorization));
    Ok(())
}
