use super::{Artifact, Channel, ReleaseId, Signed, Trust, version};
use crate::update::source::REPO;
use anyhow::{Result, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor},
};
use std::{collections::BTreeMap, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::update) enum Package {
    AppImage,
    Deb,
    Rpm,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in crate::update) struct Manifest {
    schema_version: u32,
    version: String,
    target: String,
    channel: Channel,
    pub(in crate::update) tag: String,
    notes: String,
    ipc_version: u32,
    #[serde(deserialize_with = "inventory")]
    assets: BTreeMap<String, Artifact>,
}

fn inventory<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Artifact>, D::Error> {
    struct Inventory;
    impl<'de> Visitor<'de> for Inventory {
        type Value = BTreeMap<String, Artifact>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("four unique Linux downloads")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut assets = BTreeMap::new();
            while let Some((name, asset)) = map.next_entry()? {
                if assets.len() == 4 || assets.insert(name, asset).is_some() {
                    return Err(M::Error::custom("Unexpected or duplicate Linux asset"));
                }
            }
            Ok(assets)
        }
    }
    d.deserialize_map(Inventory)
}

impl Manifest {
    pub(super) fn verify(trust: &Trust, signed: &Signed) -> Result<Self> {
        trust.authenticate(signed)?;
        let manifest: Self = serde_json::from_slice(&signed.json)?;
        ensure!(
            manifest.schema_version == 1
                && manifest.target == "linux-x64"
                && manifest.channel == trust.channel
                && manifest.ipc_version > 0,
            "Unsupported Linux update schema, platform, IPC or channel"
        );
        let workspace = version(&manifest.version)?;
        if let ReleaseId::Stable(tag) = manifest.id()? {
            ensure!(tag == workspace, "Stable version does not match tag");
        }
        ensure!(
            manifest.notes == format!("https://github.com/{REPO}/releases/tag/{}", manifest.tag),
            "Unexpected release notes URL"
        );
        let cli = format!("TUIONLY_e-tui-{}-linux-x64.tar.gz", manifest.label());
        ensure!(
            manifest.assets.contains_key(&cli)
                && [Package::AppImage, Package::Deb, Package::Rpm]
                    .into_iter()
                    .all(|kind| manifest.assets.contains_key(&manifest.name(kind)))
                && manifest.assets.values().all(Artifact::valid),
            "Invalid Linux asset inventory"
        );
        Ok(manifest)
    }

    pub(in crate::update) fn id(&self) -> Result<ReleaseId> {
        ReleaseId::parse(self.channel, &self.tag)
    }

    fn label(&self) -> &str {
        match self.channel {
            Channel::Stable => &self.version,
            Channel::Preview => &self.tag,
        }
    }

    fn name(&self, package: Package) -> String {
        let extension = match package {
            Package::AppImage => "AppImage",
            Package::Deb => "deb",
            Package::Rpm => "rpm",
        };
        format!("e-desktop-{}-linux-x64.{extension}", self.label())
    }

    pub(in crate::update) fn asset(&self, package: Package) -> (&str, &Artifact) {
        let (name, asset) = self
            .assets
            .get_key_value(&self.name(package))
            .expect("verified inventory");
        (name, asset)
    }

    pub(in crate::update) fn check_running(&self, running: &str) -> Result<()> {
        ensure!(
            self.tag == running
                && self.version == env!("CARGO_PKG_VERSION")
                && self.ipc_version == e_runtime::local_ipc::PROTOCOL_VERSION,
            "Signed release does not identify this Desktop build"
        );
        Ok(())
    }

    pub(in crate::update) fn verify_history(
        trust: &Trust,
        previous: &Signed,
        installed: &Signed,
        running: &str,
    ) -> Result<(Self, Self)> {
        let current = Self::verify(trust, installed)?;
        current.check_running(running)?;
        let previous = Self::verify(trust, previous)?;
        ensure!(previous.id()? < current.id()?, "Invalid AppImage history");
        Ok((previous, current))
    }

    pub(in crate::update) fn plan_upgrade(&self, current: &Self, running: &str) -> Result<()> {
        current.check_running(running)?;
        ensure!(
            self.channel == current.channel && self.id()? > current.id()?,
            "Update does not advance the running channel"
        );
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/linux_manifest.rs"]
pub(in crate::update) mod tests;
