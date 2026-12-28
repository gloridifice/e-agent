#[cfg(all(windows, feature = "preview"))]
use super::files;
use super::manifest::{Channel, METADATA_LIMIT, ReleaseId, Signed, Trust};
use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;
#[cfg(all(windows, feature = "preview"))]
use std::path::{Path, PathBuf};
use std::{io::Read, time::Duration};
use url::Url;

pub(super) const REPO: &str = "gloridifice/e-agent";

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
                    Channel::Stable => (
                        format!("https://github.com/{REPO}/releases/latest/download"),
                        None,
                    ),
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

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn latest_preview() -> Result<Option<String>> {
    let raw = small_remote(
        &format!("https://api.github.com/repos/{REPO}/releases?per_page=20"),
        4 * METADATA_LIMIT,
    )?;
    select_preview(&raw)
}

fn select_preview(raw: &[u8]) -> Result<Option<String>> {
    let releases: Vec<GithubRelease> = serde_json::from_slice(raw)?;
    Ok(releases
        .into_iter()
        .filter(|r| r.prerelease && !r.draft)
        .filter_map(|r| {
            ReleaseId::parse(Channel::Preview, &r.tag_name)
                .ok()
                .map(|id| (id, r.tag_name))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, tag)| tag))
}

fn small_remote(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    remote(url, Duration::from_secs(20))?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Update response is too large");
    Ok(bytes)
}

fn remote(url: &str, deadline: Duration) -> Result<impl Read + use<>> {
    let api = url.starts_with("https://api.github.com/");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(deadline))
        .timeout_connect(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut url = Url::parse(url)?;
    for _ in 0..=4 {
        ensure!(
            url.scheme() == "https"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none(),
            "Unsafe update URL"
        );
        ensure!(
            match url.host_str() {
                Some("api.github.com") => api && url.path() == format!("/repos/{REPO}/releases"),
                Some("github.com") => !api && url.path().starts_with(&format!("/{REPO}/releases/")),
                Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") =>
                    !api,
                _ => false,
            },
            "Untrusted update redirect"
        );
        let mut request = agent
            .get(url.as_str())
            .header("User-Agent", "e-desktop-updater")
            .header("Accept-Encoding", "identity");
        if api {
            request = request.header("Accept", "application/vnd.github+json");
        }
        let response = request.call()?;
        if response.status().is_redirection() {
            url = url.join(
                response
                    .headers()
                    .get("location")
                    .context("Missing update redirect location")?
                    .to_str()?,
            )?;
        } else {
            ensure!(
                response.status() == 200,
                "Update download returned HTTP {}",
                response.status()
            );
            return Ok(response.into_body().into_reader());
        }
    }
    anyhow::bail!("Too many update redirects")
}

#[cfg(test)]
#[test]
fn preview_discovery_ignores_drafts_stable_and_invalid_dates() {
    let list = br#"[
        {"tag_name":"preview-20260131.9","draft":false,"prerelease":true},
        {"tag_name":"preview-20260201.1","draft":true,"prerelease":true},
        {"tag_name":"preview-20260131.10","draft":false,"prerelease":true},
        {"tag_name":"preview-20260229.1","draft":false,"prerelease":true},
        {"tag_name":"preview-20260301.1","draft":false,"prerelease":false}
    ]"#;
    assert_eq!(
        select_preview(list).unwrap().as_deref(),
        Some("preview-20260131.10")
    );
}
