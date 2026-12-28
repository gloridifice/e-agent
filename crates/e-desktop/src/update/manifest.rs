#[cfg(windows)]
use super::files;
#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(all(target_os = "linux", test))]
pub(super) use linux::tests as fixtures;
#[cfg(target_os = "linux")]
pub(super) use linux::{Manifest, Package};

#[cfg(all(windows, test))]
#[path = "tests/manifest.rs"]
pub(super) mod tests;
use anyhow::{Context as _, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::NaiveDate;
use semver::Version;
use serde::Deserialize;
#[cfg(windows)]
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use std::io::{Read, Write};
#[cfg(windows)]
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Seek},
    path::Path,
};

#[cfg(windows)]
pub(super) const DESKTOP: &str = "e-desktop.exe";
#[cfg(windows)]
const CLIENT: &[&str] = &[
    DESKTOP,
    "e.exe",
    "e-voice-whisper.exe",
    "e-voice-sensevoice.exe",
];
#[cfg(target_os = "linux")]
pub(super) const SERVICE: &str = "e-server";
#[cfg(windows)]
pub(super) const SERVICE: &str = "e-server.exe";
#[cfg(windows)]
pub(super) const CRT: &str = "vcruntime140.dll";
#[cfg(windows)]
const SERVER: &[&str] = &[SERVICE, CRT];
#[cfg(windows)]
const LICENSES: &[&str] = &[
    "licenses/LICENSE-MIT",
    "licenses/LICENSE-APACHE",
    "licenses/KaTeX-OFL.txt",
    "licenses/gpu-lexer-MIT.txt",
    "licenses/JetBrainsMono-OFL.txt",
    "licenses/LobeHub-MIT.txt",
    "licenses/Inter-OFL.txt",
];
pub(super) const METADATA_LIMIT: u64 = 1024 * 1024;
const FILE_LIMIT: u64 = 512 * 1024 * 1024;
#[cfg(windows)]
const TARGET: &str = "windows-x64";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Channel {
    Stable,
    Preview,
}

impl Channel {
    pub(super) fn manifest(self) -> &'static str {
        #[cfg(target_os = "linux")]
        match self {
            Self::Stable => "latest-linux-x64.json",
            Self::Preview => "preview-linux-x64.json",
        }
        #[cfg(windows)]
        match self {
            Self::Stable => "latest.json",
            Self::Preview => "preview.json",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ReleaseId {
    Stable(Version),
    Preview(NaiveDate, u16),
}

impl ReleaseId {
    pub(super) fn parse(channel: Channel, tag: &str) -> Result<Self> {
        match channel {
            Channel::Stable => Ok(Self::Stable(version(
                tag.strip_prefix('v').context("Missing stable tag prefix")?,
            )?)),
            Channel::Preview => {
                let (day, seq) = tag
                    .strip_prefix("preview-")
                    .and_then(|tag| tag.split_once('.'))
                    .context("Invalid Preview tag")?;
                ensure!(
                    day.len() == 8 && day.bytes().all(|b| b.is_ascii_digit()),
                    "Invalid Preview date"
                );
                ensure!(
                    !seq.starts_with('0')
                        && seq.len() <= 4
                        && !seq.is_empty()
                        && seq.bytes().all(|b| b.is_ascii_digit()),
                    "Invalid Preview sequence"
                );
                Ok(Self::Preview(
                    NaiveDate::parse_from_str(day, "%Y%m%d")?,
                    seq.parse()?,
                ))
            }
        }
    }
}

fn version(value: &str) -> Result<Version> {
    let parsed = Version::parse(value)?;
    ensure!(
        parsed.pre.is_empty() && parsed.build.is_empty(),
        "Expected a plain workspace version"
    );
    Ok(parsed)
}

#[derive(Clone)]
pub(super) struct Trust {
    pub(super) channel: Channel,
    pub(super) label: &'static str,
    key: [u8; 32],
}

impl Trust {
    pub(super) fn new(channel: Channel, label: &'static str, spki: &str) -> Result<Self> {
        let key = STANDARD.decode(spki)?;
        let raw = key
            .strip_prefix(&[
                0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
            ])
            .context("Expected Ed25519 SPKI")?;
        Ok(Self {
            channel,
            label,
            key: raw.try_into()?,
        })
    }

    pub(super) fn fingerprint(&self) -> String {
        hex(&Sha256::digest(self.key))
    }

    fn authenticate(&self, signed: &Signed) -> Result<()> {
        ensure!(
            signed.json.len() as u64 <= METADATA_LIMIT && signed.sig.len() == 64,
            "Invalid signed manifest size"
        );
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, self.key)
            .verify(&signed.json, &signed.sig)
            .map_err(|_| {
                anyhow::anyhow!(
                    "Update manifest signature does not match this build's trust anchor"
                )
            })?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn verify(&self, signed: &Signed) -> Result<Manifest> {
        Manifest::verify(self, signed)
    }

    #[cfg(windows)]
    pub(super) fn verify(&self, signed: &Signed) -> Result<Manifest> {
        self.authenticate(signed)?;
        let manifest: Manifest = serde_json::from_slice(&signed.json)?;
        manifest.validate(self.channel)?;
        Ok(manifest)
    }
}

#[derive(Clone)]
pub(super) struct Signed {
    pub(super) json: Vec<u8>,
    pub(super) sig: Vec<u8>,
}

#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Component {
    revision: u64,
    #[serde(rename = "builtVersion")]
    built_version: String,
    inputs: String,
    files: BTreeMap<String, Artifact>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[cfg_attr(target_os = "linux", serde(deny_unknown_fields))]
pub(super) struct Artifact {
    pub(super) size: u64,
    pub(super) sha256: String,
}

impl Artifact {
    fn valid(&self) -> bool {
        (1..=FILE_LIMIT).contains(&self.size) && is_digest(&self.sha256)
    }

    pub(super) fn transfer(
        &self,
        source: impl Read,
        mut out: impl Write,
        mut progress: impl FnMut(u64),
    ) -> Result<()> {
        let mut source = source.take(self.size + 1);
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        let mut total = 0;
        loop {
            let n = source.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            ensure!(total <= self.size, "Update file exceeds signed size");
            hash.update(&buffer[..n]);
            out.write_all(&buffer[..n])?;
            progress(total);
        }
        ensure!(
            self.size == total && hex(&hash.finalize()) == self.sha256,
            "Update file SHA-256 or size mismatch"
        );
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn check(&self, path: &Path) -> Result<()> {
        let file = files::open_regular(path)?;
        self.transfer(file, std::io::sink(), |_| {})
            .with_context(|| format!("Verification failed: {}", path.display()))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(windows)]
#[derive(Clone, Debug, Deserialize)]
struct Components {
    client: Component,
    server: Component,
}

#[cfg(windows)]
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Manifest {
    schema_version: u32,
    version: String,
    target: String,
    channel: Channel,
    pub(super) tag: String,
    ipc_version: u32,
    components: Components,
    assets: BTreeMap<String, Artifact>,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum UpdateKind {
    ClientOnly,
    FullBundle,
}

#[cfg(target_os = "linux")]
#[derive(PartialEq, Eq)]
pub(super) enum UpdateKind {
    FullBundle,
    Managed(Package),
}

#[cfg(windows)]
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct UpgradePlan {
    pub(super) kind: UpdateKind,
    pub(super) files: Vec<String>,
}

#[cfg(windows)]
impl Manifest {
    pub(super) fn id(&self) -> Result<ReleaseId> {
        ReleaseId::parse(self.channel, &self.tag)
    }

    fn validate(&self, channel: Channel) -> Result<()> {
        ensure!(
            self.schema_version == 1 && self.target == TARGET && self.channel == channel,
            "Unsupported update schema, platform or channel"
        );
        let release_version = version(&self.version)?;
        let id = self.id()?;
        if let ReleaseId::Stable(tag) = &id {
            ensure!(*tag == release_version, "Version does not match tag");
        }
        for (part, names) in [
            (&self.components.client, CLIENT),
            (&self.components.server, SERVER),
        ] {
            ensure!(
                part.revision > 0
                    && is_digest(&part.inputs)
                    && version(&part.built_version)? <= release_version,
                "Invalid component identity"
            );
            if let ReleaseId::Preview(day, seq) = &id {
                let revision =
                    day.format("%Y%m%d").to_string().parse::<u64>()? * 10_000 + u64::from(*seq);
                ensure!(
                    part.revision == revision && part.built_version == self.version,
                    "Invalid Preview component revision or built version"
                );
            }
            ensure!(
                part.files.len() == names.len()
                    && names
                        .iter()
                        .all(|name| part.files.get(*name).is_some_and(Artifact::valid)),
                "Invalid component inventory"
            );
        }
        self.archive_for(UpdateKind::ClientOnly)?;
        Ok(())
    }

    pub(super) fn release_label(&self) -> &str {
        if self.channel == Channel::Preview {
            &self.tag
        } else {
            &self.version
        }
    }

    pub(super) fn archive_for(&self, kind: UpdateKind) -> Result<(String, &Artifact)> {
        let label = self.release_label();
        let bundle = match kind {
            UpdateKind::ClientOnly => "client",
            UpdateKind::FullBundle => "full",
        };
        let name = format!("UPDATER_{label}-{TARGET}-{bundle}.zip");
        let asset = self
            .assets
            .get(&name)
            .filter(|a| a.valid())
            .with_context(|| format!("Missing or invalid signed {bundle} archive"))?;
        Ok((name, asset))
    }

    pub(super) fn desktop(&self) -> &Artifact {
        &self.components.client.files[DESKTOP]
    }
    pub(super) fn runtime(&self) -> &Artifact {
        &self.components.server.files[CRT]
    }

    pub(super) fn binary(&self, name: &str) -> Option<&Artifact> {
        self.components
            .client
            .files
            .get(name)
            .or_else(|| self.components.server.files.get(name))
    }

    pub(super) fn matches_build(&self) -> bool {
        self.components.client.built_version == env!("CARGO_PKG_VERSION")
            && self.ipc_version == e_runtime::local_ipc::PROTOCOL_VERSION
    }

    pub(super) fn identifies_running(&self, running_tag: &str) -> bool {
        self.tag == running_tag && self.matches_build()
    }

    pub(super) fn plan_upgrade(&self, current: &Self, running_tag: &str) -> Result<UpgradePlan> {
        ensure!(
            current.identifies_running(running_tag),
            "The signed baseline does not identify the running build"
        );
        ensure!(
            self.id()? > current.id()? && version(&self.version)? >= version(&current.version)?,
            "Update would go backward"
        );
        for (new, old) in [
            (&self.components.client, &current.components.client),
            (&self.components.server, &current.components.server),
        ] {
            ensure!(
                new.revision >= old.revision,
                "Update would downgrade a component"
            );
            // Preview assigns a new release revision to both components even when their bytes are unchanged.
            ensure!(
                new.revision != old.revision || new == old,
                "A component changed without advancing its revision"
            );
        }
        let kind = self.update_kind(current);
        let mut files: Vec<_> = CLIENT
            .iter()
            .chain(SERVER)
            .filter(|name| self.binary(name) != current.binary(name))
            .map(|name| (*name).to_owned())
            .collect();
        ensure!(
            !files.is_empty(),
            "The release does not contain any changed binaries"
        );
        files.extend(LICENSES.iter().map(|name| (*name).to_owned()));
        self.archive_for(kind)?;
        Ok(UpgradePlan { kind, files })
    }

    pub(super) fn update_kind(&self, current: &Self) -> UpdateKind {
        if self.ipc_version != current.ipc_version
            || self.components.server.files != current.components.server.files
        {
            UpdateKind::FullBundle
        } else {
            UpdateKind::ClientOnly
        }
    }

    pub(super) fn check_installed(&self, install: &Path) -> Result<()> {
        for (name, art) in self
            .components
            .client
            .files
            .iter()
            .chain(&self.components.server.files)
        {
            art.check(&install.join(name))?;
        }
        Ok(())
    }

    pub(super) fn check_staged_licenses(
        &self,
        kind: UpdateKind,
        source: &Path,
        next: &Path,
    ) -> Result<()> {
        files::fixed_directory(&next.join("licenses"))?;
        let mut source = files::open_regular(source)?;
        self.archive_for(kind)?
            .1
            .transfer(&mut source, io::sink(), |_| {})?;
        source.rewind()?;
        let mut archive = zip::ZipArchive::new(source)?;
        for name in LICENSES {
            let mut signed = Vec::new();
            archive
                .by_name(name)?
                .take(METADATA_LIMIT + 1)
                .read_to_end(&mut signed)?;
            ensure!(
                files::read_small(&next.join(name), METADATA_LIMIT)? == signed,
                "Staged license does not match the signed archive: {name}"
            );
        }
        Ok(())
    }

    pub(super) fn extract_plan(
        &self,
        source: &Path,
        next: &Path,
        plan: &UpgradePlan,
    ) -> Result<()> {
        let mut archive = zip::ZipArchive::new(files::open_regular(source)?)?;
        let server = if plan.kind == UpdateKind::FullBundle {
            SERVER
        } else {
            &[]
        };
        let allowlist = CLIENT.iter().chain(server).chain(LICENSES);
        ensure!(
            archive.len() == allowlist.clone().count(),
            "Unexpected update ZIP inventory"
        );
        fs::create_dir(next)?;
        fs::create_dir(next.join("licenses"))?;
        for &name in allowlist {
            let entry = archive.by_name(name)?;
            ensure!(
                entry.enclosed_name().is_some() && entry.is_file() && !entry.is_symlink(),
                "Unsafe update ZIP entry"
            );
            let dest = plan
                .files
                .iter()
                .any(|file| file == name)
                .then(|| files::new_file(&next.join(name)))
                .transpose()?;
            match (self.binary(name), dest) {
                (Some(expected), dest) => {
                    ensure!(
                        entry.size() == expected.size,
                        "Unexpected update ZIP member size: {name}"
                    );
                    if let Some(mut dest) = dest {
                        expected.transfer(entry, &mut dest, |_| {})?;
                        dest.sync_all()?;
                    } else {
                        expected.transfer(entry, io::sink(), |_| {})?;
                    }
                }
                (None, Some(mut dest)) => {
                    let size = io::copy(&mut entry.take(METADATA_LIMIT + 1), &mut dest)?;
                    ensure!(size <= METADATA_LIMIT, "Oversized license entry: {name}");
                    dest.sync_all()?;
                }
                (None, None) => {}
            }
        }
        Ok(())
    }
}
