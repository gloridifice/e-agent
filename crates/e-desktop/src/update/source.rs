#[cfg(all(windows, feature = "preview"))]
use super::files;
use super::{
    PrepareError, Progress,
    manifest::{Artifact, Channel, METADATA_LIMIT, Signed, Trust},
};
use crate::releases::{Origin, newest, remote, small_remote, stable_download};
use anyhow::{Result, ensure};
#[cfg(all(windows, feature = "preview"))]
use std::path::{Path, PathBuf};
use std::{
    fs::File,
    io::{self, Cursor, Read, Seek},
    sync::mpsc,
    thread,
    time::Duration,
};

#[derive(Clone)]
pub(super) enum Source {
    #[cfg(all(windows, feature = "preview"))]
    Local(PathBuf),
    Remote,
}

impl Source {
    pub(super) fn local(&self) -> bool {
        match self {
            #[cfg(all(windows, feature = "preview"))]
            Self::Local(_) => true,
            Self::Remote => false,
        }
    }

    pub(super) fn latest(&self, trust: &Trust) -> Result<Option<Signed>> {
        match self {
            #[cfg(all(windows, feature = "preview"))]
            Self::Local(dir) => local_signed(dir, trust.channel).map(Some),
            Self::Remote => newest(|origin| {
                let (base, expected) =
                    if origin == Origin::GitHub && trust.channel == Channel::Stable {
                        (stable_download(), None)
                    } else {
                        let Some(tag) = origin.tag(trust.channel)? else {
                            return Ok(None);
                        };
                        (origin.release(&tag), Some(tag))
                    };
                let signed = remote_signed(&base, trust.channel)?;
                let manifest = trust.verify(&signed)?;
                ensure!(
                    expected.is_none_or(|tag| manifest.tag == tag),
                    "Published tag mismatch"
                );
                Ok(Some((manifest.id()?, signed)))
            }),
        }
    }

    pub(super) fn baseline(&self, trust: &Trust, running: &str) -> Result<Signed> {
        match self {
            #[cfg(all(windows, feature = "preview"))]
            Self::Local(dir) => local_signed(&dir.join("releases").join(running), trust.channel),
            Self::Remote => {
                let read = |origin: Origin| {
                    let signed = remote_signed(&origin.release(running), trust.channel)?;
                    ensure!(
                        trust.verify(&signed)?.tag == running,
                        "Baseline tag mismatch"
                    );
                    Ok(signed)
                };
                read(Origin::GitHub).or_else(|_: anyhow::Error| read(Origin::Gitee))
            }
        }
    }

    pub(super) fn download(
        &self,
        tag: &str,
        name: &str,
        asset: &Artifact,
        out: &mut File,
        mut progress: impl FnMut(Progress),
    ) -> Result<(), PrepareError> {
        let mut transfer = |source: Box<dyn Read + Send>| {
            let mut last = 0;
            out.set_len(0)
                .and_then(|_| out.rewind())
                .map_err(|e| PrepareError::Transfer(e.into()))?;
            asset
                .transfer(source, &mut *out, |done| {
                    let percent = (done * 100 / asset.size) as u8;
                    if percent != last {
                        progress(Progress::Transfer(percent));
                        last = percent;
                    }
                })
                .map_err(|error| {
                    if error.is::<io::Error>() {
                        PrepareError::Transfer(error)
                    } else {
                        PrepareError::Unavailable(error)
                    }
                })
        };
        match self {
            #[cfg(all(windows, feature = "preview"))]
            Self::Local(dir) => {
                files::fixed_directory(dir).map_err(PrepareError::Transfer)?;
                transfer(Box::new(
                    files::open_regular(&dir.join(name)).map_err(PrepareError::Transfer)?,
                ))
            }
            Self::Remote => {
                let (winner, stream) =
                    race(tag, name, asset.size).map_err(PrepareError::Transfer)?;
                if let Err(first) = transfer(stream) {
                    let other = match winner {
                        Origin::GitHub => Origin::Gitee,
                        Origin::Gitee => Origin::GitHub,
                    };
                    let url = format!("{}/{name}", other.release(tag));
                    let retry = remote(&url, Duration::from_secs(300)).map_err(|_| first)?;
                    transfer(Box::new(retry))?;
                }
                Ok(())
            }
        }
    }
}

// Keep the winning response open. A losing request reads at most a prefix, even
// on hosts which ignore Range, and never writes to the staging file.
fn race(tag: &str, name: &str, size: u64) -> Result<(Origin, Box<dyn Read + Send>)> {
    let (tx, rx) = mpsc::channel();
    for origin in [Origin::GitHub, Origin::Gitee] {
        let url = format!("{}/{name}", origin.release(tag));
        let sender = tx.clone();
        thread::Builder::new().spawn(move || {
            let open = || -> Result<Box<dyn Read + Send>> {
                let mut stream = remote(&url, Duration::from_secs(300))?;
                let mut prefix = vec![0; size.min(128 * 1024) as usize];
                stream.read_exact(&mut prefix)?;
                Ok(Box::new(Cursor::new(prefix).chain(stream)))
            };
            let _ = sender.send((origin, open()));
        })?;
    }
    drop(tx);
    let (origin, first) = rx.recv()?;
    if let Ok(stream) = first {
        return Ok((origin, stream));
    }
    let (other, second) = rx.recv()?;
    Ok((other, second?))
}

#[cfg(all(windows, feature = "preview"))]
fn local_signed(dir: &Path, channel: Channel) -> Result<Signed> {
    files::fixed_directory(dir)?;
    let name = channel.manifest();
    Ok(Signed {
        json: files::read_small(&dir.join(name), METADATA_LIMIT)?,
        sig: files::read_small(&dir.join(format!("{name}.sig")), 64)?,
    })
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "downloads the latest mirrored Stable client archive; requires UPDATE_PUBLIC_KEY"]
fn public_mirror_serves_the_publishers_signed_client() -> Result<()> {
    use super::manifest::UpdateKind;
    use anyhow::Context as _;

    let trust = Trust::new(
        Channel::Stable,
        "stable",
        &std::env::var("UPDATE_PUBLIC_KEY")?,
    )?;
    let tag = Origin::Gitee
        .tag(Channel::Stable)?
        .context("No complete mirror release")?;
    let primary = remote_signed(&Origin::GitHub.release(&tag), trust.channel)?;
    let copy = remote_signed(&Origin::Gitee.release(&tag), trust.channel)?;
    ensure!(
        primary.json == copy.json && primary.sig == copy.sig,
        "Mirror manifest differs"
    );
    let manifest = trust.verify(&copy)?;
    ensure!(manifest.tag == tag, "Unexpected release");
    let (name, asset) = manifest.archive_for(UpdateKind::ClientOnly)?;
    let mut file = tempfile::tempfile()?;
    Source::Remote
        .download(&tag, &name, asset, &mut file, |_| {})
        .map_err(|error| match error {
            PrepareError::Transfer(e) | PrepareError::Unavailable(e) => e,
        })?;
    file.rewind()?;
    asset.transfer(file, io::sink(), |_| {})
}

fn remote_signed(base: &str, channel: Channel) -> Result<Signed> {
    let name = channel.manifest();
    Ok(Signed {
        json: small_remote(&format!("{base}/{name}"), METADATA_LIMIT)?,
        sig: small_remote(&format!("{base}/{name}.sig"), 64)?,
    })
}
