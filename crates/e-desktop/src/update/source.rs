#[cfg(all(windows, feature = "preview"))]
use super::files;
use super::{
    PrepareError, Progress,
    manifest::{Artifact, Channel, METADATA_LIMIT, Signed, Transfer, Trust},
};
use crate::releases::{Origin, Remote, newest, run, stable_download};
use anyhow::{Context as _, Result, ensure};
use reqwest::Response;
#[cfg(all(windows, feature = "preview"))]
use std::path::{Path, PathBuf};
use std::{
    fs::File,
    io::{self, Seek},
    time::Duration,
};
use tokio::time::timeout;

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
            Self::Remote => run(async |remote| {
                newest(async |origin| {
                    let (base, expected) =
                        if origin == Origin::GitHub && trust.channel == Channel::Stable {
                            (stable_download(), None)
                        } else {
                            let Some(tag) = origin.tag(remote, trust.channel).await? else {
                                return Ok(None);
                            };
                            (origin.release(&tag), Some(tag))
                        };
                    let signed = remote_signed(remote, &base, trust.channel).await?;
                    let manifest = trust.verify(&signed)?;
                    ensure!(
                        expected.is_none_or(|tag| manifest.tag == tag),
                        "Published tag mismatch"
                    );
                    Ok(Some((manifest.id()?, signed)))
                })
                .await
            }),
        }
    }

    pub(super) fn baseline(&self, trust: &Trust, running: &str) -> Result<Signed> {
        match self {
            #[cfg(all(windows, feature = "preview"))]
            Self::Local(dir) => local_signed(&dir.join("releases").join(running), trust.channel),
            Self::Remote => run(async |remote| {
                let (_, signed) = first_valid(async |origin| {
                    let signed =
                        remote_signed(remote, &origin.release(running), trust.channel).await?;
                    ensure!(
                        trust.verify(&signed)?.tag == running,
                        "Baseline tag mismatch"
                    );
                    Ok(signed)
                })
                .await?;
                Ok(signed)
            }),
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
        match self {
            #[cfg(all(windows, feature = "preview"))]
            Self::Local(dir) => {
                files::fixed_directory(dir).map_err(PrepareError::Transfer)?;
                let file = files::open_regular(&dir.join(name)).map_err(PrepareError::Transfer)?;
                asset
                    .transfer(file, out, percentages(asset, &mut progress))
                    .map_err(classify)
            }
            Self::Remote => run(async |remote| {
                download(asset, out, &mut progress, async |origin| {
                    remote
                        .open(&format!("{}/{name}", origin.release(tag)))
                        .await
                })
                .await
            }),
        }
    }
}

fn percentages(asset: &Artifact, progress: &mut impl FnMut(Progress)) -> impl FnMut(u64) {
    let mut last = 0;
    move |done| {
        let percent = (done * 100 / asset.size) as u8;
        if percent != last {
            progress(Progress::Transfer(percent));
            last = percent;
        }
    }
}

// Both candidates must represent the same fixed identity. Returning drops the
// losing future and its response, including a read stalled during the probe.
async fn first_valid<T>(read: impl AsyncFn(Origin) -> Result<T>) -> Result<(Origin, T)> {
    let github = read(Origin::GitHub);
    let gitee = read(Origin::Gitee);
    tokio::pin!(github, gitee);
    let (first, result, other, pending) = tokio::select! {
        result = &mut github => (Origin::GitHub, result, Origin::Gitee, gitee),
        result = &mut gitee => (Origin::Gitee, result, Origin::GitHub, github),
    };
    match result {
        Ok(value) => Ok((first, value)),
        Err(error) => pending
            .await
            .map(|value| (other, value))
            .with_context(|| format!("{first:?}: {error:#}; {other:?} failed")),
    }
}

async fn download(
    asset: &Artifact,
    out: &mut File,
    progress: &mut impl FnMut(Progress),
    open: impl AsyncFn(Origin) -> Result<Response>,
) -> Result<(), PrepareError> {
    let (winner, (prefix, response)) = first_valid(async |origin| {
        timeout(Duration::from_secs(25), async {
            let mut response = open(origin).await?;
            let target = asset.size.min(128 * 1024) as usize;
            let mut prefix = Vec::with_capacity(target);
            while prefix.len() < target {
                let chunk = response.chunk().await?.context("Truncated update prefix")?;
                prefix.extend_from_slice(&chunk);
            }
            Ok((prefix, response))
        })
        .await
        .context("Update probe timed out")?
    })
    .await
    .map_err(PrepareError::Transfer)?;
    let Err(first) = stream(asset, out, progress, &prefix, response).await else {
        return Ok(());
    };
    let other = match winner {
        Origin::GitHub => Origin::Gitee,
        Origin::Gitee => Origin::GitHub,
    };
    progress(Progress::Transfer(0));
    let context = || format!("{winner:?}: {first:#}; {other:?} failed");
    let response = open(other)
        .await
        .with_context(context)
        .map_err(PrepareError::Transfer)?;
    stream(asset, out, progress, &[], response)
        .await
        .map_err(|second| {
            let error = second.context(context());
            if retryable(&first) {
                PrepareError::Transfer(error)
            } else {
                classify(error)
            }
        })
}

async fn stream(
    asset: &Artifact,
    out: &mut File,
    progress: &mut impl FnMut(Progress),
    prefix: &[u8],
    mut response: Response,
) -> Result<()> {
    out.set_len(0)?;
    out.rewind()?;
    let mut report = percentages(asset, progress);
    let mut transfer = Transfer::default();
    report(transfer.append(asset, prefix, out)?);
    while let Some(chunk) = response.chunk().await? {
        report(transfer.append(asset, &chunk, out)?);
    }
    transfer.finish(asset)
}

fn retryable(error: &anyhow::Error) -> bool {
    error.is::<io::Error>() || error.is::<reqwest::Error>()
}

fn classify(error: anyhow::Error) -> PrepareError {
    if retryable(&error) {
        PrepareError::Transfer(error)
    } else {
        PrepareError::Unavailable(error)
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

async fn remote_signed(remote: &Remote, base: &str, channel: Channel) -> Result<Signed> {
    let url = format!("{base}/{}", channel.manifest());
    let sig_url = format!("{url}.sig");
    let (json, sig) = tokio::try_join!(
        remote.small(&url, METADATA_LIMIT),
        remote.small(&sig_url, 64)
    )?;
    Ok(Signed { json, sig })
}

#[cfg(test)]
#[path = "tests/download.rs"]
mod tests;

#[cfg(all(test, windows))]
#[test]
#[ignore = "downloads the latest mirrored Stable client archive; requires UPDATE_PUBLIC_KEY"]
fn public_mirror_serves_the_publishers_signed_client() -> Result<()> {
    use super::manifest::UpdateKind;
    let trust = Trust::new(
        Channel::Stable,
        "stable",
        &std::env::var("UPDATE_PUBLIC_KEY")?,
    )?;
    let (tag, copy) = run(async |remote| -> Result<_> {
        let tag = Origin::Gitee
            .tag(remote, Channel::Stable)
            .await?
            .context("No complete mirror release")?;
        let primary = remote_signed(remote, &Origin::GitHub.release(&tag), trust.channel).await?;
        let copy = remote_signed(remote, &Origin::Gitee.release(&tag), trust.channel).await?;
        ensure!(
            primary.json == copy.json && primary.sig == copy.sig,
            "Mirror manifest differs"
        );
        Ok((tag, copy))
    })?;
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
