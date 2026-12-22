use super::SOURCE_LIMIT;
use std::{net::IpAddr, sync::LazyLock, time::Duration};
use tokio::{
    runtime,
    sync::{Semaphore, SemaphorePermit, mpsc},
    time::timeout,
};
use url::{Host, Url};

static NETWORK: LazyLock<Option<runtime::Runtime>> = LazyLock::new(|| {
    runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("reply-images")
        .enable_all()
        .build()
        .ok()
});
static SLOTS: Semaphore = Semaphore::const_new(4);

type Response = (Url, Vec<u8>, SemaphorePermit<'static>);

pub(super) fn fetch(urls: Vec<Url>) -> mpsc::Receiver<Response> {
    let (tx, rx) = mpsc::channel(4);
    if let Some(runtime) = NETWORK.as_ref() {
        for url in urls {
            let tx = tx.clone();
            runtime.spawn(async move {
                let work = async {
                    let permit = SLOTS.acquire().await.ok()?;
                    let bytes = download(&url).await?;
                    tx.send((url, bytes, permit)).await.ok()
                };
                tokio::select! {
                    _ = tx.closed() => (),
                    _ = timeout(Duration::from_secs(12), work) => (),
                }
            });
        }
    }
    rx
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !matches!(
            v4.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(v6) => {
            matches!(v6.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    v6.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002 | 0x3fff, ..]
                )
        }
    }
}

async fn download(url: &Url) -> Option<Vec<u8>> {
    if !matches!(url.scheme(), "http" | "https")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let mut client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    match url.host()? {
        Host::Domain(name) => {
            if !name.trim_end_matches('.').contains('.') {
                return None;
            }
            // Pin the verified answers so the connector cannot resolve the host again.
            let addresses: Vec<_> = tokio::net::lookup_host((name, url.port_or_known_default()?))
                .await
                .ok()?
                .filter(|addr| public(addr.ip()))
                .take(8)
                .collect();
            if addresses.is_empty() {
                return None;
            }
            client = client.resolve_to_addrs(name, &addresses);
        }
        Host::Ipv4(ip) if public(ip.into()) => (),
        Host::Ipv6(ip) if public(ip.into()) => (),
        _ => return None,
    }
    let mut response = client.build().ok()?.get(url.clone()).send().await.ok()?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|n| n > SOURCE_LIMIT as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > SOURCE_LIMIT - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_image_addresses_are_eligible() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "169.254.169.254",
            "172.31.1.2",
            "192.168.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "fe80::1",
            "2002:7f00:1::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public(ip.parse().unwrap()));
        }
    }

    #[test]
    #[ignore = "requires direct public HTTPS access"]
    fn public_png_download() {
        let mut responses = fetch(vec![
            Url::parse("https://www.w3.org/assets/logos/w3c-2025-transitional/w3c-72x48.png")
                .unwrap(),
        ]);
        let (_, bytes, _) = responses.blocking_recv().expect("public image");
        assert!(super::super::decode_source(&bytes).is_some());
    }
}
