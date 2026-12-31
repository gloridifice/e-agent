//! Shared release identities and bounded reads from the publisher and its mirror.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    GitHub,
    Gitee,
}

impl Origin {
    pub(crate) fn release(self, tag: &str) -> String {
        let host = match self {
            Self::GitHub => "github.com",
            Self::Gitee => "gitee.com",
        };
        format!("https://{host}/{REPO}/releases/download/{tag}")
    }

    pub(crate) fn tag(self, channel: Channel) -> Result<Option<String>> {
        match (self, channel) {
            (Self::GitHub, Channel::Preview) => latest_preview(),
            (Self::GitHub, Channel::Stable) => {
                let raw = small_remote(
                    &format!("{}/{STABLE_MANIFEST}", stable_download()),
                    METADATA_LIMIT,
                )?;
                stable_release(&raw).map(Some)
            }
            (Self::Gitee, _) => {
                let raw = small_remote(
                    &format!("https://gitee.com/api/v5/repos/{REPO}/releases?per_page=100"),
                    4 * METADATA_LIMIT,
                )?;
                mirror_tag(&raw, channel)
            }
        }
    }
}

fn mirror_tag(raw: &[u8], channel: Channel) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
    }
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        prerelease: bool,
        assets: Vec<Asset>,
    }
    let releases: Vec<Release> = serde_json::from_slice(raw)?;
    Ok(releases
        .into_iter()
        .filter(|r| {
            r.prerelease == (channel == Channel::Preview)
                && r.assets.iter().any(|a| a.name == "SHA256SUMS")
        })
        .filter_map(|r| Some((ReleaseId::parse(channel, &r.tag_name).ok()?, r.tag_name)))
        .max()
        .map(|(_, tag)| tag))
}

pub(crate) fn newest<T: Send>(
    lookup: impl Fn(Origin) -> Result<Option<(ReleaseId, T)>> + Sync,
) -> Result<Option<T>> {
    let (github, mirror) = std::thread::scope(|scope| {
        let mirror = std::thread::Builder::new().spawn_scoped(scope, || lookup(Origin::Gitee));
        let primary = lookup(Origin::GitHub);
        let secondary = mirror.map_err(anyhow::Error::from).and_then(|thread| {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("Mirror lookup failed"))?
        });
        (primary, secondary)
    });
    match (github, mirror) {
        (Ok(Some((a, primary))), Ok(Some((b, secondary)))) => {
            Ok(Some(if b > a { secondary } else { primary }))
        }
        (Ok(Some((_, value))), _) | (_, Ok(Some((_, value)))) => Ok(Some(value)),
        (Err(error), _) => Err(error),
        (Ok(None), _) => Ok(None),
    }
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
    let (channel, current) =
        PREVIEW_TAG.map_or((Channel::Stable, STABLE_TAG), |tag| (Channel::Preview, tag));
    let latest = newest(|origin| {
        let Some(tag) = origin.tag(channel)? else {
            return Ok(None);
        };
        Ok(Some((ReleaseId::parse(channel, &tag)?, tag)))
    })?
    .context("No published release found")?;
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
    remote(url, Duration::from_secs(8))?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Update response is too large");
    Ok(bytes)
}

pub(crate) fn remote(url: &str, deadline: Duration) -> Result<impl Read + use<>> {
    let mut url = Url::parse(url)?;
    let mirror = url.host_str() == Some("gitee.com");
    let api =
        url.host_str() == Some("api.github.com") || (mirror && url.path().starts_with("/api/"));
    let api_path = format!("/repos/{REPO}/releases");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(deadline))
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_recv_response(Some(Duration::from_secs(10)))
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
                Some("gitee.com") if mirror && api => url.path() == format!("/api/v5{api_path}"),
                Some("gitee.com") if mirror =>
                    url.path()
                        .starts_with(&format!("/{REPO}/releases/download/"))
                        || url.path().starts_with(&format!("/{REPO}/attach_files/")),
                Some("foruda.gitee.com") =>
                    mirror && !api && url.path().starts_with("/attach_file/"),
                Some("api.github.com") => !mirror && api && url.path() == api_path,
                Some("github.com") =>
                    !mirror && !api && url.path().starts_with(&format!("/{REPO}/releases/")),
                Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") =>
                    !mirror && !api,
                _ => false,
            },
            "Untrusted update redirect"
        );
        let mut request = agent
            .get(url.as_str())
            .header("User-Agent", "e-desktop-updater")
            .header("Accept-Encoding", "identity");
        if api && !mirror {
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
fn mirror_ignores_incomplete_and_wrong_channel_releases() -> Result<()> {
    let feed = br#"[
        {"tag_name":"v2.0.0","prerelease":false,"assets":[{"name":"latest.json"}]},
        {"tag_name":"v1.12.0","prerelease":true,"assets":[{"name":"SHA256SUMS"}]},
        {"tag_name":"v1.9.0","prerelease":false,"assets":[{"name":"SHA256SUMS"}]},
        {"tag_name":"v1.10.0","prerelease":false,"assets":[{"name":"SHA256SUMS"}]}
    ]"#;
    assert_eq!(
        mirror_tag(feed, Channel::Stable)?.as_deref(),
        Some("v1.10.0")
    );
    assert_eq!(mirror_tag(feed, Channel::Preview)?, None);
    Ok(())
}

#[test]
fn discovery_prefers_newest_verified_candidate_and_tolerates_one_outage() -> Result<()> {
    for (github, mirror, expected) in [
        ("v1.10.0", "v1.9.0", "v1.10.0"),
        ("v1.9.0", "v1.10.0", "v1.10.0"),
        ("invalid", "v1.9.0", "v1.9.0"),
        ("v1.9.0", "invalid", "v1.9.0"),
    ] {
        let selected = newest(|origin| {
            let tag = if origin == Origin::GitHub {
                github
            } else {
                mirror
            };
            Ok(Some((ReleaseId::parse(Channel::Stable, tag)?, tag)))
        })?;
        assert_eq!(selected, Some(expected));
    }
    assert!(newest::<()>(|_| anyhow::bail!("offline")).is_err());
    Ok(())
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
