use super::REPO;
use anyhow::{Context as _, Result, ensure};
use reqwest::{Client, Response, redirect::Policy};
use std::time::Duration;
use tokio::time::timeout;
use url::Url;

pub(crate) struct Remote(Client);

pub(crate) fn run<T, E: From<anyhow::Error>>(
    operation: impl AsyncFnOnce(&Remote) -> Result<T, E>,
) -> Result<T, E> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("Initialize update runtime")?;
    runtime.block_on(async {
        let client = Client::builder()
            .https_only(true)
            .redirect(Policy::none())
            .user_agent("e-desktop-updater")
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(15))
            // Leave room for a 512 MiB package at 300 KiB/s. Metadata and
            // prefix probes have independent, much shorter deadlines.
            .timeout(Duration::from_secs(30 * 60))
            .build()
            .context("Initialize update client")?;
        operation(&Remote(client)).await
    })
}

impl Remote {
    pub(crate) async fn small(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        timeout(Duration::from_secs(8), async {
            let mut response = self.open(url).await?;
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    (bytes.len() + chunk.len()) as u64 <= limit,
                    "Update response is too large"
                );
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        })
        .await
        .context("Update metadata timed out")?
    }

    pub(crate) async fn open(&self, url: &str) -> Result<Response> {
        let mut url = Url::parse(url)?;
        let mirror = url.host_str() == Some("gitee.com");
        let api =
            url.host_str() == Some("api.github.com") || (mirror && url.path().starts_with("/api/"));
        for _ in 0..=4 {
            ensure!(allowed(&url, mirror, api), "Untrusted update URL");
            let mut request = self
                .0
                .get(url.clone())
                .header("Accept-Encoding", "identity");
            if api && !mirror {
                request = request.header("Accept", "application/vnd.github+json");
            }
            let response = request.send().await.map_err(reqwest::Error::without_url)?;
            if !response.status().is_redirection() {
                ensure!(
                    response.status() == 200,
                    "Update download returned HTTP {}",
                    response.status()
                );
                return Ok(response);
            }
            url = url.join(
                response
                    .headers()
                    .get("location")
                    .context("Missing update redirect location")?
                    .to_str()?,
            )?;
        }
        anyhow::bail!("Too many update redirects")
    }
}

fn allowed(url: &Url, mirror: bool, api: bool) -> bool {
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let path = url.path();
    match (mirror, api, url.host_str()) {
        (true, true, Some("gitee.com")) => path == format!("/api/v5/repos/{REPO}/releases"),
        (true, false, Some("gitee.com")) => {
            path.starts_with(&format!("/{REPO}/releases/download/"))
                || path.starts_with(&format!("/{REPO}/attach_files/"))
        }
        (true, false, Some("foruda.gitee.com")) => path.starts_with("/attach_file/"),
        (false, true, Some("api.github.com")) => path == format!("/repos/{REPO}/releases"),
        (false, false, Some("github.com")) => path.starts_with(&format!("/{REPO}/releases/")),
        (
            false,
            false,
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com"),
        ) => true,
        _ => false,
    }
}

#[test]
fn redirects_stay_on_the_initial_origin_and_endpoint_class() {
    for (url, permitted) in [
        ("https://foruda.gitee.com/attach_file/pkg", true),
        ("http://foruda.gitee.com/attach_file/pkg", false),
        ("https://foruda.gitee.com/other/pkg", false),
        (
            "https://gitee.com/other/repo/releases/download/v1/pkg",
            false,
        ),
        ("https://release-assets.githubusercontent.com/pkg", false),
        (
            "https://gitee.com/api/v5/repos/gloridifice/e-agent/releases",
            false,
        ),
    ] {
        assert_eq!(
            allowed(&Url::parse(url).unwrap(), true, false),
            permitted,
            "{url}"
        );
    }
}
