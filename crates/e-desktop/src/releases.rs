//! Shared release identities and bounded GitHub reads. Only the Windows updater verifies packages.
use anyhow::{Context as _, Result, ensure};
use chrono::NaiveDate;
use semver::Version;
use serde::Deserialize;
use std::{io::Read, time::Duration};
use url::Url;

pub(crate) const REPO: &str = "gloridifice/e-agent";
pub(crate) const METADATA_LIMIT: u64 = 1024 * 1024;
pub(crate) const STABLE_TAG: &str = concat!("v", env!("CARGO_PKG_VERSION"));
pub(crate) const STABLE_MANIFEST: &str = if cfg!(target_os = "macos") {
    "latest-macos-arm64.json"
} else if cfg!(target_os = "linux") {
    "latest-linux-x64.json"
} else {
    "latest.json"
};
#[cfg(all(windows, target_arch = "x86_64", feature = "update-rehearsal"))]
pub(crate) const PREVIEW_TAG: Option<&str> = option_env!("E_DESKTOP_REHEARSAL_TAG");
#[cfg(not(all(windows, target_arch = "x86_64", feature = "update-rehearsal")))]
pub(crate) const PREVIEW_TAG: Option<&str> = option_env!("E_DESKTOP_PREVIEW_TAG");

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Channel {
    Stable,
    Preview,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReleaseId {
    Stable(Version),
    Preview(NaiveDate, u16),
}

impl ReleaseId {
    pub(crate) fn parse(channel: Channel, tag: &str) -> Result<Self> {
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

pub(crate) fn version(value: &str) -> Result<Version> {
    let parsed = Version::parse(value)?;
    ensure!(
        parsed.pre.is_empty() && parsed.build.is_empty(),
        "Expected a plain workspace version"
    );
    Ok(parsed)
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

#[derive(Default)]
pub(crate) enum ManualCheck {
    #[default]
    Idle,
    Checking,
    Current,
    Available(String),
    Failed(String),
}

pub(crate) fn stable_download() -> String {
    format!("https://github.com/{REPO}/releases/latest/download")
}

fn stable_release(raw: &[u8]) -> Result<String> {
    #[derive(Deserialize)]
    struct Metadata {
        channel: Channel,
        tag: String,
        version: String,
    }
    let release: Metadata = serde_json::from_slice(raw)?;
    ensure!(
        release.channel == Channel::Stable
            && release.tag.strip_prefix('v') == Some(release.version.as_str()),
        "Expected a stable release with a matching tag"
    );
    Ok(release.tag)
}

pub(crate) fn newer_release() -> Result<Option<String>> {
    let (channel, current, latest) = if let Some(tag) = PREVIEW_TAG {
        (
            Channel::Preview,
            tag,
            latest_preview()?.context("No published Preview found")?,
        )
    } else {
        let data = small_remote(
            &format!("{}/{STABLE_MANIFEST}", stable_download()),
            METADATA_LIMIT,
        )?;
        (Channel::Stable, STABLE_TAG, stable_release(&data)?)
    };
    Ok(
        (ReleaseId::parse(channel, &latest)? > ReleaseId::parse(channel, current)?)
            .then_some(latest),
    )
}

pub(crate) fn latest_preview() -> Result<Option<String>> {
    let raw = small_remote(
        &format!("https://api.github.com/repos/{REPO}/releases?per_page=20"),
        4 * METADATA_LIMIT,
    )?;
    preview_from_feed(&raw)
}

fn preview_from_feed(raw: &[u8]) -> Result<Option<String>> {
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

pub(crate) fn small_remote(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    remote(url, Duration::from_secs(20))?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Update response is too large");
    Ok(bytes)
}

pub(crate) fn remote(url: &str, deadline: Duration) -> Result<impl Read + use<>> {
    let mut url = Url::parse(url)?;
    let api = url.host_str() == Some("api.github.com");
    let api_path = format!("/repos/{REPO}/releases");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(deadline))
        .timeout_connect(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into();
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
                Some("api.github.com") => api && url.path() == api_path,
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

#[test]
fn stable_lookup_rejects_wrong_channel_and_mismatched_versions() -> Result<()> {
    let release = br#"{"channel":"stable","tag":"v1.2.3","version":"1.2.3"}"#;
    assert_eq!(stable_release(release)?, "v1.2.3");
    for invalid in [
        r#"{"channel":"preview","tag":"v1.2.3","version":"1.2.3"}"#,
        r#"{"channel":"stable","tag":"v1.2.4","version":"1.2.3"}"#,
    ] {
        assert!(stable_release(invalid.as_bytes()).is_err());
    }
    Ok(())
}

#[test]
fn preview_feed_uses_numeric_order_and_only_published_preview_tags() -> Result<()> {
    let data = br#"[
        {"tag_name":"preview-20260531.11","prerelease":true,"draft":true},
        {"tag_name":"v2.0.0","prerelease":false,"draft":false},
        {"tag_name":"preview-20260601.1","prerelease":false,"draft":false},
        {"tag_name":"preview-20260631.1","prerelease":true,"draft":false},
        {"tag_name":"preview-20260531.9","prerelease":true,"draft":false},
        {"tag_name":"preview-20260531.10","prerelease":true,"draft":false},
        {"tag_name":"preview-20260530.12","prerelease":true,"draft":false}
    ]"#;
    assert_eq!(
        preview_from_feed(data)?.as_deref(),
        Some("preview-20260531.10")
    );
    Ok(())
}
