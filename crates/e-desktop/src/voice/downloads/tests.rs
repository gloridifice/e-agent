use super::*;
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
};

#[tokio::test]
async fn interruption_releases_stalled_response_and_resume_does_not_duplicate_bytes() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let model = &MODELS[0];
    let root = stage(tmp.path(), model);
    fs::create_dir_all(root.join("model"))?;
    let server = TcpListener::bind("127.0.0.1:0")?;
    let part = Part {
        url: format!("http://{}/file", server.local_addr()?),
        path: root.join("model/weights.bin"),
        asset: Asset {
            size: 6,
            sha256: String::new(),
        },
    };
    let (notify, events) = async_channel::bounded(1);
    let state = State {
        notify,
        value: Default::default(),
        resources: Default::default(),
    };
    let task = Transfer {
        dir: tmp.path(),
        stage: &root,
        state: &state,
        mirror: "",
        client: Client::builder().no_proxy().build()?,
    };
    let peer = std::thread::spawn(move || -> std::io::Result<()> {
        for resumed in [false, true] {
            let (mut socket, _) = server.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            let headers = BufReader::new(&socket)
                .lines()
                .map_while(Result::ok)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_lowercase();
            if resumed {
                assert!(headers.contains("range: bytes=3-"));
                socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\n\r\ndef")?;
            } else {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabc")?;
                let mut buf = [0];
                let _ = socket.read(&mut buf);
            }
        }
        Ok(())
    });
    let (tx, rx) = async_channel::bounded(1);
    let mut p = Progress::new(model, Phase::Connecting);
    p.total = 6;
    let stop = async {
        while state.snapshot().is_none_or(|p| p.bytes != 3) {
            events.recv().await.unwrap();
        }
        tx.send(Request {
            model,
            action: Action::Pause,
            mirror: String::new(),
        })
        .await
        .unwrap();
    };
    let transfer = interruptible(&rx, async {
        task.download(&mut p, &part, 0).await?;
        Ok(Phase::Installing)
    });
    let (phase, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(transfer, stop)
    })
    .await?;
    assert_eq!(phase?, Phase::Paused);
    assert_eq!(fs::read(&part.path)?, b"abc");
    tokio::time::timeout(Duration::from_secs(5), task.download(&mut p, &part, 0)).await??;
    peer.join().unwrap()?;
    assert_eq!(fs::read(&part.path)?, b"abcdef");
    Ok(())
}

#[tokio::test]
async fn recovered_download_can_be_cancelled_without_deleting_installed_weights() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let model = &MODELS[0];
    let path = stage(tmp.path(), model);
    fs::create_dir_all(path.join("engine"))?;
    fs::write(path.join("engine/e-voice.exe"), b"partial")?;
    fs::write(model.path(tmp.path()), b"keep")?;
    let (mgr, events) = Manager::new(tmp.path().into(), false);
    tokio::time::timeout(Duration::from_secs(5), async {
        while mgr.snapshot().is_none_or(|p| p.phase != Phase::Paused) {
            events.recv().await.unwrap();
        }
        assert_eq!(mgr.snapshot().unwrap().bytes, 7);
        let saved = tmp.path().join("saved");
        fs::rename(&path, &saved).unwrap();
        fs::write(&path, b"blocked").unwrap();
        mgr.request(model, Action::Cancel, String::new());
        while !mgr
            .snapshot()
            .is_some_and(|p| matches!(p.phase, Phase::CleanupFailed(_)))
        {
            events.recv().await.unwrap();
        }
        fs::remove_file(&path).unwrap();
        fs::rename(saved, &path).unwrap();
        mgr.request(model, Action::Cancel, String::new());
        while mgr.snapshot().is_none_or(|p| p.phase != Phase::Cancelled) {
            events.recv().await.unwrap();
        }
    })
    .await?;
    assert!(!path.exists());
    assert_eq!(fs::read(model.path(tmp.path()))?, b"keep");
    Ok(())
}

#[test]
fn signed_manifest_binds_exact_engine_and_bytes() -> Result<()> {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let mut key = vec![0x30, 0x2a, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 3, 0x21, 0];
    key.extend(pair.public_key().as_ref());
    let key = STANDARD.encode(key);
    let mut data = br#"{"target":"windows-x64","channel":"stable","version":"2.2.0","assets":{"e-voice-whisper-v1-windows-x64.exe":{"size":3,"sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}}}"#.to_vec();
    let sig = pair.sign(&data);
    let bundle = tempfile::tempdir()?;
    let root = bundle.path().join("staged");
    let source = bundle.path().join(asset_name(&MODELS[0]));
    fs::write(bundle.path().join("latest.json"), &data)?;
    fs::write(bundle.path().join("latest.json.sig"), sig.as_ref())?;
    fs::write(&source, b"abc")?;
    stage_bundle(bundle.path(), &root, &MODELS[0], &key)?;
    assert_eq!(fs::read(root.join("e-voice.exe"))?, b"abc");
    assert!(signed_asset(&data, sig.as_ref(), &MODELS[0], KEY).is_err());
    fs::write(source, b"xyz")?;
    assert!(
        stage_bundle(bundle.path(), &root, &MODELS[0], &key)
            .unwrap_err()
            .is::<Corrupt>()
    );
    assert!(signed_asset(&data, sig.as_ref(), &MODELS[3], &key).is_err());
    data.push(b' ');
    assert!(signed_asset(&data, sig.as_ref(), &MODELS[0], &key).is_err());
    Ok(())
}
