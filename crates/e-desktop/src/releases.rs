//! Shared release identities and bounded reads from the publisher and its mirror.
use anyhow::{Context as _, Result, ensure};
use chrono::NaiveDate;
use semver::Version;
use serde::Deserialize;
mod http;
pub(crate) use http::{Remote, run};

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
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn release(self, tag: &str) -> String {
        let host = match self {
            Self::GitHub => "github.com",
            Self::Gitee => "gitee.com",
        };
        format!("https://{host}/{REPO}/releases/download/{tag}")
    }

    pub(crate) async fn tag(self, remote: &Remote, channel: Channel) -> Result<Option<String>> {
        if self == Self::GitHub && channel == Channel::Stable {
            let raw = remote
                .small(
                    &format!("{}/{STABLE_MANIFEST}", stable_download()),
                    METADATA_LIMIT,
                )
                .await?;
            return stable_release(&raw).map(Some);
        }
        let (api, per_page) = match self {
            Self::GitHub => ("api.github.com", 30),
            Self::Gitee => ("gitee.com/api/v5", 100),
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
        let mut best = None;
        for page in 1..=10 {
            let url = format!(
                "https://{api}/repos/{REPO}/releases?per_page={per_page}&direction=desc&page={page}"
            );
            let next = async {
                let raw = remote.small(&url, 4 * METADATA_LIMIT).await?;
                feed(&raw, channel, self)
            };
            match tokio::time::timeout_at(deadline, next).await {
                Ok(Ok(batch)) => {
                    best = best.max(batch.best);
                    // Preview numbers advance in publication order on GitHub.
                    // Mirror repairs can backfill older tags out of order.
                    if batch.count < per_page || (self == Self::GitHub && best.is_some()) {
                        break;
                    }
                }
                _ if best.is_some() => break,
                Ok(Err(error)) => return Err(error),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(best.map(|(_, tag)| tag))
    }
}

struct Page {
    best: Option<(ReleaseId, String)>,
    count: usize,
}

fn feed(raw: &[u8], channel: Channel, origin: Origin) -> Result<Page> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
    }
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        prerelease: bool,
        draft: Option<bool>,
        assets: Option<Vec<Asset>>,
    }
    let releases: Vec<Release> = serde_json::from_slice(raw)?;
    let count = releases.len();
    let best = releases
        .into_iter()
        .filter(|r| {
            r.prerelease == (channel == Channel::Preview)
                && match origin {
                    Origin::GitHub => r.draft == Some(false),
                    Origin::Gitee => {
                        r.draft != Some(true)
                            && r.assets.iter().flatten().any(|a| a.name == "SHA256SUMS")
                    }
                }
        })
        .filter_map(|r| Some((ReleaseId::parse(channel, &r.tag_name).ok()?, r.tag_name)))
        .max();
    Ok(Page { best, count })
}

pub(crate) async fn newest<T>(
    lookup: impl AsyncFn(Origin) -> Result<Option<(ReleaseId, T)>>,
) -> Result<Option<T>> {
    let (github, mirror) = tokio::join!(lookup(Origin::GitHub), lookup(Origin::Gitee));
    match (github, mirror) {
        (Ok(Some((a, primary))), Ok(Some((b, secondary)))) => {
            Ok(Some(if b > a { secondary } else { primary }))
        }
        (Ok(Some((_, value))), _) | (_, Ok(Some((_, value)))) => Ok(Some(value)),
        (Err(primary), Err(mirror)) => {
            Err(mirror.context(format!("GitHub: {primary:#}; Gitee failed")))
        }
        (Err(error), Ok(None)) => Err(error.context("GitHub failed")),
        (Ok(None), Err(error)) => Err(error.context("Gitee failed")),
        (Ok(None), Ok(None)) => Ok(None),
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
    let latest = run(async |remote| {
        newest(async |origin| {
            let Some(tag) = origin.tag(remote, channel).await? else {
                return Ok(None);
            };
            Ok(Some((ReleaseId::parse(channel, &tag)?, tag)))
        })
        .await
    })?
    .context("No published release found")?;
    Ok(
        (ReleaseId::parse(channel, &latest)? > ReleaseId::parse(channel, current)?)
            .then_some(latest),
    )
}

#[test]
fn mirror_ignores_incomplete_and_wrong_channel_releases() -> Result<()> {
    let data = br#"[
        {"tag_name":"v2.0.0","prerelease":false,"assets":[{"name":"latest.json"}]},
        {"tag_name":"v1.12.0","prerelease":true,"assets":[{"name":"SHA256SUMS"}]},
        {"tag_name":"v1.9.0","prerelease":false,"assets":[{"name":"SHA256SUMS"}]},
        {"tag_name":"v1.10.0","prerelease":false,"assets":[{"name":"SHA256SUMS"}]}
    ]"#;
    assert_eq!(
        feed(data, Channel::Stable, Origin::Gitee)?
            .best
            .map(|v| v.1)
            .as_deref(),
        Some("v1.10.0")
    );
    assert_eq!(feed(data, Channel::Preview, Origin::Gitee)?.best, None);
    Ok(())
}

#[tokio::test]
async fn discovery_prefers_newest_verified_candidate_and_tolerates_one_outage() -> Result<()> {
    for (github, mirror, expected) in [
        ("v1.10.0", "v1.9.0", "v1.10.0"),
        ("v1.9.0", "v1.10.0", "v1.10.0"),
        ("invalid", "v1.9.0", "v1.9.0"),
        ("v1.9.0", "invalid", "v1.9.0"),
    ] {
        let selected = newest(async |origin| {
            let tag = if origin == Origin::GitHub {
                github
            } else {
                mirror
            };
            Ok(Some((ReleaseId::parse(Channel::Stable, tag)?, tag)))
        })
        .await?;
        assert_eq!(selected, Some(expected));
    }
    let error = newest::<()>(async |origin| match origin {
        Origin::GitHub => anyhow::bail!("timeout"),
        Origin::Gitee => anyhow::bail!("HTTP 502"),
    })
    .await
    .unwrap_err();
    let reason = format!("{error:#}");
    for detail in ["GitHub", "timeout", "Gitee", "HTTP 502"] {
        assert!(reason.contains(detail), "missing {detail} in {reason}");
    }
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
        feed(data, Channel::Preview, Origin::GitHub)?
            .best
            .map(|v| v.1)
            .as_deref(),
        Some("preview-20260531.10")
    );
    Ok(())
}
