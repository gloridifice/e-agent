#[cfg(all(windows, feature = "preview"))]
use super::files;
use super::manifest::{Channel, METADATA_LIMIT, Signed, Trust};
use crate::releases::{REPO, latest_preview, remote, small_remote, stable_download};
use anyhow::{Result, ensure};
#[cfg(all(windows, feature = "preview"))]
use std::path::{Path, PathBuf};
use std::{io::Read, time::Duration};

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
            Self::Remote => {
                let (base, tag) = match trust.channel {
                    Channel::Stable => (stable_download(), None),
                    Channel::Preview => {
                        let Some(tag) = latest_preview()? else {
                            return Ok(None);
                        };
                        (release_url(&tag), Some(tag))
                    }
                };
                let signed = remote_signed(&base, trust.channel)?;
                if let Some(tag) = tag {
                    ensure!(
                        trust.verify(&signed)?.tag == tag,
                        "Published Preview tag mismatch"
                    );
                }
                Ok(Some(signed))
            }
        }
    }

    pub(super) fn baseline(&self, trust: &Trust, running: &str) -> Result<Signed> {
        match self {
            #[cfg(all(windows, feature = "preview"))]
            Self::Local(dir) => local_signed(&dir.join("releases").join(running), trust.channel),
            Self::Remote => remote_signed(&release_url(running), trust.channel),
        }
    }

    pub(super) fn archive(&self, tag: &str, name: &str) -> Result<Box<dyn Read>> {
        match self {
            #[cfg(all(windows, feature = "preview"))]
            Self::Local(dir) => {
                files::fixed_directory(dir)?;
                Ok(Box::new(files::open_regular(&dir.join(name))?))
            }
            Self::Remote => Ok(Box::new(remote(
                &format!("{}/{name}", release_url(tag)),
                Duration::from_secs(300),
            )?)),
        }
    }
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

fn release_url(tag: &str) -> String {
    format!("https://github.com/{REPO}/releases/download/{tag}")
}

fn remote_signed(base: &str, channel: Channel) -> Result<Signed> {
    let name = channel.manifest();
    Ok(Signed {
        json: small_remote(&format!("{base}/{name}"), METADATA_LIMIT)?,
        sig: small_remote(&format!("{base}/{name}.sig"), 64)?,
    })
}
