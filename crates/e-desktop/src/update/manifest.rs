use super::files;
use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::NaiveDate;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
};

pub(super) const DESKTOP: &str = "e-desktop.exe";
const CLIENT: &[&str] = &[
    DESKTOP,
    "e.exe",
    "e-voice-whisper.exe",
    "e-voice-sensevoice.exe",
];
const SERVER: &[&str] = &["e-server.exe", "vcruntime140.dll"];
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
const TARGET: &str = "windows-x64";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Channel {
    Stable,
    Preview,
}

impl Channel {
    pub(super) fn manifest(self) -> &'static str {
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

    pub(super) fn verify(&self, signed: &Signed) -> Result<Manifest> {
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

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Component {
    revision: u64,
    #[serde(rename = "builtVersion")]
    built_version: String,
    inputs: String,
    files: BTreeMap<String, Artifact>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct Artifact {
    pub(super) size: u64,
    sha256: String,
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

#[derive(Clone, Debug, Deserialize)]
struct Components {
    client: Component,
    server: Component,
}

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
        self.archive()?;
        Ok(())
    }

    pub(super) fn archive(&self) -> Result<(String, &Artifact)> {
        let label = if self.channel == Channel::Preview {
            &self.tag
        } else {
            &self.version
        };
        let name = format!("UPDATER_{label}-{TARGET}-client.zip");
        let asset = self
            .assets
            .get(&name)
            .filter(|a| a.valid())
            .context("Missing or invalid signed client archive")?;
        Ok((name, asset))
    }

    pub(super) fn desktop(&self) -> &Artifact {
        &self.components.client.files[DESKTOP]
    }
    pub(super) fn runtime(&self) -> &Artifact {
        &self.components.server.files["vcruntime140.dll"]
    }

    pub(super) fn identifies_running(&self, running_tag: &str) -> bool {
        self.tag == running_tag && self.components.client.built_version == env!("CARGO_PKG_VERSION")
    }

    pub(super) fn check_upgrade(&self, current: &Self, running_tag: &str) -> Result<()> {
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
        ensure!(
            current.ipc_version == e_runtime::local_ipc::PROTOCOL_VERSION
                && self.ipc_version == current.ipc_version,
            "IPC changes require a manual upgrade"
        );
        ensure!(
            self.components.server.files == current.components.server.files,
            "Service changes require a manual upgrade"
        );
        if CLIENT.iter().any(|n| {
            *n != DESKTOP && self.components.client.files[*n] != current.components.client.files[*n]
        }) {
            bail!("Changes to companion executables require a manual upgrade");
        }
        ensure!(
            self.desktop() != current.desktop(),
            "The release does not contain a new Desktop executable"
        );
        Ok(())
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

    pub(super) fn extract(&self, source: &Path, destination: &Path) -> Result<()> {
        let mut archive = zip::ZipArchive::new(files::open_regular(source)?)?;
        let count = CLIENT.len() + LICENSES.len();
        ensure!(archive.len() == count, "Unexpected update ZIP inventory");
        // Iterating by the exact allowlist also detects aliases and missing entries.
        for name in CLIENT.iter().chain(LICENSES) {
            let entry = archive.by_name(name)?;
            ensure!(
                entry.enclosed_name().is_some() && entry.is_file() && !entry.is_symlink(),
                "Unsafe update ZIP entry"
            );
            if let Some(expected) = self.components.client.files.get(*name) {
                ensure!(
                    entry.size() == expected.size,
                    "Update ZIP member has an unexpected size"
                );
                if *name == DESKTOP {
                    let mut dest = files::new_file(destination)?;
                    expected.transfer(entry, &mut dest, |_| {})?;
                    dest.sync_all()?;
                } else {
                    expected.transfer(entry, std::io::sink(), |_| {})?;
                }
            } else {
                ensure!(entry.size() <= METADATA_LIMIT, "Oversized license entry");
            }
        }
        Ok(())
    }
}
