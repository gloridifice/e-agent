use super::*;
use std::fs::File;
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

pub(in crate::update) struct Bundle {
    pub(in crate::update) manifest: Manifest,
    pub(in crate::update) contents: BTreeMap<String, Vec<u8>>,
}

impl Bundle {
    pub(in crate::update) fn baseline() -> Self {
        let contents: BTreeMap<String, Vec<u8>> = CLIENT
            .iter()
            .chain(SERVER)
            .chain(LICENSES)
            .map(|name| (name.to_string(), format!("original {name}").into_bytes()))
            .collect();
        let component = |names: &[&str]| Component {
            revision: 1,
            built_version: env!("CARGO_PKG_VERSION").into(),
            inputs: hex(&Sha256::digest(b"inputs")),
            files: names
                .iter()
                .map(|&name| (name.into(), artifact(&contents[name])))
                .collect(),
        };
        let baseline = Self {
            manifest: Manifest {
                schema_version: 1,
                version: env!("CARGO_PKG_VERSION").into(),
                target: TARGET.into(),
                channel: Channel::Stable,
                tag: concat!("v", env!("CARGO_PKG_VERSION")).into(),
                ipc_version: e_runtime::local_ipc::PROTOCOL_VERSION,
                components: Components {
                    client: component(CLIENT),
                    server: component(SERVER),
                },
                assets: BTreeMap::new(),
            },
            contents,
        };
        baseline.with_archives()
    }

    pub(in crate::update) fn candidate(&self, skip: u64, changes: &[(&str, &[u8])]) -> Self {
        let mut manifest = self.manifest.clone();
        let mut version = Version::parse(&manifest.version).unwrap();
        version.patch += skip;
        manifest.version = version.to_string();
        manifest.tag = format!("v{version}");
        let mut contents = self.contents.clone();
        for &(name, bytes) in changes {
            contents.insert(name.into(), bytes.into());
        }
        for (names, part) in [
            (CLIENT, &mut manifest.components.client),
            (SERVER, &mut manifest.components.server),
        ] {
            if names
                .iter()
                .any(|name| contents[*name] != self.contents[*name])
            {
                part.revision += skip;
                for &name in names {
                    part.files.insert(name.into(), artifact(&contents[name]));
                }
            }
        }
        Self { manifest, contents }.with_archives()
    }

    fn with_archives(mut self) -> Self {
        self.manifest.assets = ["client", "full"]
            .into_iter()
            .map(|kind| {
                (
                    format!("UPDATER_{}-windows-x64-{kind}.zip", self.manifest.version),
                    artifact(b"bundle"),
                )
            })
            .collect();
        self
    }

    pub(in crate::update) fn plan_from(&self, old: &Self) -> Result<UpgradePlan> {
        self.manifest.plan_upgrade(&old.manifest, &old.manifest.tag)
    }

    pub(in crate::update) fn write_files(
        &self,
        dir: &Path,
        names: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<()> {
        fs::create_dir_all(dir.join("licenses"))?;
        for name in names {
            fs::write(dir.join(name.as_ref()), &self.contents[name.as_ref()])?;
        }
        Ok(())
    }

    pub(in crate::update) fn all_files(&self) -> impl Iterator<Item = &str> {
        self.contents.keys().map(String::as_str)
    }

    pub(in crate::update) fn bump_protocol(&mut self) {
        self.manifest.ipc_version += 1;
    }

    fn zip(&self, path: &Path, kind: UpdateKind) -> Result<()> {
        let mut zip = ZipWriter::new(File::create(path)?);
        for &name in CLIENT
            .iter()
            .chain(if kind == UpdateKind::FullBundle {
                SERVER
            } else {
                &[]
            })
            .chain(LICENSES)
        {
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(&self.contents[name])?;
        }
        zip.finish()?;
        Ok(())
    }
}

fn artifact(bytes: &[u8]) -> Artifact {
    Artifact {
        size: bytes.len() as u64,
        sha256: hex(&Sha256::digest(bytes)),
    }
}

#[test]
fn plans_skipped_releases_by_signed_inventory_not_by_latest_release_shape() -> Result<()> {
    let old = Bundle::baseline();
    for (name, kind) in [
        (DESKTOP, UpdateKind::ClientOnly),
        ("e.exe", UpdateKind::ClientOnly),
        (SERVICE, UpdateKind::FullBundle),
        (CRT, UpdateKind::FullBundle),
    ] {
        let new = old.candidate(3, &[(name, b"new binary")]);
        let plan = new.plan_from(&old)?;
        assert_eq!(plan.kind, kind);
        assert_eq!(
            plan.files
                .iter()
                .filter(|name| !name.starts_with("licenses/"))
                .map(String::as_str)
                .collect::<Vec<_>>(),
            [name]
        );
    }
    let mut changed_protocol = old.candidate(3, &[(DESKTOP, b"new desktop")]);
    changed_protocol.bump_protocol();
    assert_eq!(
        changed_protocol.plan_from(&old)?.kind,
        UpdateKind::FullBundle
    );
    changed_protocol
        .manifest
        .assets
        .retain(|name, _| name.ends_with("-client.zip"));
    assert!(
        changed_protocol
            .plan_from(&old)
            .unwrap_err()
            .to_string()
            .contains("full archive")
    );
    Ok(())
}

#[test]
fn rejects_release_downgrade_and_inconsistent_component_revisions() {
    let old = Bundle::baseline();
    let current = old.candidate(2, &[(SERVICE, b"new server")]);
    assert!(
        old.plan_from(&current)
            .unwrap_err()
            .to_string()
            .contains("go backward")
    );
    let mut regression = old.candidate(3, &[(DESKTOP, b"new desktop")]);
    assert!(
        regression
            .plan_from(&current)
            .unwrap_err()
            .to_string()
            .contains("downgrade a component")
    );
    regression.manifest.components.server.revision = current.manifest.components.server.revision;
    assert!(
        regression
            .plan_from(&current)
            .unwrap_err()
            .to_string()
            .contains("without advancing its revision")
    );
    let no_binary_changes = old.candidate(4, &[]);
    assert!(
        no_binary_changes
            .plan_from(&old)
            .unwrap_err()
            .to_string()
            .contains("changed binaries")
    );
}

#[test]
fn extracts_only_planned_files_and_verifies_even_unchanged_binaries() -> Result<()> {
    let old = Bundle::baseline();
    let root = tempdir()?;
    for (index, changed) in ["e.exe", SERVICE].into_iter().enumerate() {
        let mut candidate = old.candidate(1, &[(changed, b"next binary")]);
        let plan = candidate.plan_from(&old)?;
        let source = root.path().join(format!("asset-{index}.zip"));
        let next = root.path().join(format!("next-{index}"));
        candidate.zip(&source, plan.kind)?;
        candidate.manifest.extract_plan(&source, &next, &plan)?;
        assert_eq!(fs::read(next.join(changed))?, b"next binary");
        assert_eq!(
            fs::read(next.join("licenses/LICENSE-MIT"))?,
            candidate.contents["licenses/LICENSE-MIT"]
        );
        assert!(!next.join(DESKTOP).try_exists()?);
        candidate.contents.get_mut(DESKTOP).unwrap()[0] ^= 1;
        candidate.zip(&source, plan.kind)?;
        assert!(
            candidate
                .manifest
                .extract_plan(
                    &source,
                    &root.path().join(format!("corrupt-{index}")),
                    &plan
                )
                .unwrap_err()
                .to_string()
                .contains("SHA-256")
        );
    }
    Ok(())
}
