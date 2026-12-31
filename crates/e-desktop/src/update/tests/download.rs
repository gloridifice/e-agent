use super::*;
use sha2::{Digest as _, Sha256};
use std::{cell::Cell, io::Read};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn response(bytes: Vec<u8>, stall: bool) -> Result<Response> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.unwrap();
        let mut request = BufReader::new(&mut peer).lines();
        while let Some(line) = request.next_line().await.unwrap() {
            if line.is_empty() {
                break;
            }
        }
        let size = bytes.len() + usize::from(stall);
        peer.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        peer.write_all(&bytes).await.unwrap();
        if stall {
            std::future::pending::<()>().await;
        }
    });
    Ok(reqwest::Client::builder()
        .no_proxy()
        .read_timeout(Duration::from_secs(1))
        .build()?
        .get(url)
        .send()
        .await?)
}

#[tokio::test]
async fn stalled_truncated_and_corrupt_winners_restart_from_zero() -> Result<()> {
    let bytes = vec![7; 192 * 1024];
    let asset = Artifact {
        size: bytes.len() as u64,
        sha256: digest(&bytes),
    };
    for (bad, stall) in [
        (vec![8; bytes.len()], false),
        (vec![8; 140 * 1024], false),
        (vec![8; 140 * 1024], true),
    ] {
        let mut out = tempfile::tempfile()?;
        let reset = Cell::new(false);
        let mut progress = Vec::new();
        let result = timeout(
            Duration::from_secs(8),
            download(
                &asset,
                &mut out,
                &mut |event| {
                    if let Progress::Transfer(n) = event {
                        if n == 0 {
                            reset.set(true);
                        }
                        progress.push(n);
                    }
                },
                async |origin| match origin {
                    Origin::GitHub => response(bad.clone(), stall).await,
                    Origin::Gitee if reset.get() => response(bytes.clone(), false).await,
                    Origin::Gitee => std::future::pending().await,
                },
            ),
        )
        .await?;
        result.map_err(|e| match e {
            PrepareError::Transfer(e) | PrepareError::Unavailable(e) => e,
        })?;
        assert!(progress.windows(2).any(|pair| pair[0] > 0 && pair[1] == 0));
        assert_eq!(progress.last(), Some(&100));
        out.rewind()?;
        let mut saved = Vec::new();
        out.read_to_end(&mut saved)?;
        assert!(saved == bytes);
    }
    Ok(())
}

#[tokio::test]
async fn corrupt_winner_and_unreachable_backup_keep_both_reasons_and_allow_retry() -> Result<()> {
    let asset = Artifact {
        size: 3,
        sha256: digest(b"new"),
    };
    let mut out = tempfile::tempfile()?;
    let result = download(&asset, &mut out, &mut |_| {}, async |origin| match origin {
        Origin::GitHub => response(b"bad".to_vec(), false).await,
        Origin::Gitee => anyhow::bail!("HTTP 404"),
    })
    .await;
    let Err(PrepareError::Transfer(error)) = result else {
        panic!("expected retryable failure")
    };
    let reason = format!("{error:#}");
    assert!(
        reason.contains("SHA-256") && reason.contains("404"),
        "{reason}"
    );
    Ok(())
}
