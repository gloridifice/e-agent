use std::{io::ErrorKind, time::Duration};

use serde_json::{json, Value};
use tokio::{
    io::{self, AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use super::{Connection, Endpoint, MAX_FRAME_BYTES};

#[tokio::test]
async fn local_ipc_uses_one_listener_for_canonical_aliases_and_multiple_connections() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::new(root.path().join("state")).unwrap();
    let alias = Endpoint::new(root.path().join(".").join("state")).unwrap();
    assert_eq!(endpoint.state_dir(), alias.state_dir());
    let mut listener = endpoint.listen().unwrap();
    assert_eq!(alias.listen().err().unwrap().kind(), ErrorKind::WouldBlock);

    let accept = async {
        let mut first = listener.accept().await?.negotiate().await?;
        let mut second = listener.accept().await?.negotiate().await?;
        let first_message = first.recv::<String>().await?;
        let second_message = second.recv::<String>().await?;
        Ok::<_, std::io::Error>((first, second, first_message, second_message))
    };
    let clients = async {
        let mut first = alias.connect().await?;
        first.send("first").await?;
        let mut second = endpoint.connect().await?;
        second.send("second").await?;
        Ok::<_, std::io::Error>((first, second))
    };
    let (first, second, a, b) = timeout(Duration::from_secs(5), async {
        tokio::try_join!(accept, clients).map(|(accept, _)| accept)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(a.as_deref(), Some("first"));
    assert_eq!(b.as_deref(), Some("second"));
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    assert_eq!(first.peer_pid(), Some(std::process::id()));
    drop(listener);
    assert_eq!(alias.listen().err().unwrap().kind(), ErrorKind::WouldBlock);
    drop((first, second));
    #[cfg(not(windows))]
    let _restarted = alias.listen().unwrap();
    // Windows can retain a pipe instance until pending I/O cancellation completes.
    #[cfg(windows)]
    let _restarted = timeout(Duration::from_secs(2), async {
        loop {
            match alias.listen() {
                Err(error) if error.raw_os_error() == Some(5) => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                result => break result,
            }
        }
    })
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn local_ipc_fences_bind_and_launch_during_maintenance() {
    let root = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::new(root.path().join("state")).unwrap();
    let maintenance = endpoint.lock_maintenance().unwrap();
    assert_eq!(
        endpoint.listen().err().unwrap().kind(),
        ErrorKind::WouldBlock
    );
    let connecting = endpoint.connect_or_launch();
    tokio::pin!(connecting);
    assert!(timeout(Duration::from_millis(150), &mut connecting)
        .await
        .is_err());
    drop(maintenance);
    let reservation = endpoint.reserve_service().unwrap();
    assert_eq!(
        endpoint.lock_maintenance().unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert_eq!(
        endpoint.try_lock_service().unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert!(matches!(
        endpoint.connect().await.err().unwrap().kind(),
        ErrorKind::NotFound | ErrorKind::ConnectionRefused
    ));
    let mut listener = reservation.listen().unwrap();
    let _maintenance = endpoint.lock_maintenance().unwrap();
    timeout(Duration::from_secs(2), async {
        let accept = async { listener.accept().await?.negotiate().await };
        tokio::try_join!(connecting, accept)
    })
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn local_ipc_rejects_old_and_future_clients_before_dispatch() {
    for version in [
        51,
        52,
        super::PROTOCOL_VERSION - 1,
        super::PROTOCOL_VERSION + 1,
    ] {
        assert_client_rejected(version).await;
    }
}

async fn assert_client_rejected(version: u32) {
    let root = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::new(root.path().join("state")).unwrap();
    let mut listener = endpoint.listen().unwrap();
    let server = async {
        let err = listener
            .accept()
            .await
            .unwrap()
            .negotiate()
            .await
            .err()
            .expect("service accepted an incompatible client");
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains("incompatible session protocol"));
    };
    let peer = async {
        let mut stream = endpoint.platform.connect().await.unwrap();
        let hello = format!(r#"{{"type":"hello","version":{version}}}"#);
        stream
            .write_all(&(hello.len() as u32).to_be_bytes())
            .await
            .unwrap();
        stream.write_all(hello.as_bytes()).await.unwrap();
        let size = stream.read_u32().await.unwrap();
        assert!(size < 256);
        let mut reply = vec![0; size as usize];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).unwrap(),
            json!({"type": "incompatible", "version": super::PROTOCOL_VERSION})
        );
    };
    timeout(Duration::from_secs(5), async {
        tokio::join!(server, peer);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn local_ipc_rejects_v52_service_without_sending_an_application_frame() {
    for reply in ["incompatible", "welcome"] {
        let root = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::new(root.path().join("state")).unwrap();
        let mut listener = endpoint.listen().unwrap();
        let service = async {
            let mut peer = Connection::new(listener.accept().await.unwrap().stream);
            assert_eq!(
                peer.recv::<Value>().await.unwrap(),
                Some(json!({"type": "hello", "version": super::PROTOCOL_VERSION}))
            );
            peer.send(&json!({"type": reply, "version": 52}))
                .await
                .unwrap();
            assert_eq!(peer.recv::<Value>().await.unwrap(), None);
        };
        let client = async {
            let err = endpoint
                .connect_or_launch()
                .await
                .err()
                .expect("client accepted a v52 service");
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("peer version 52"));
        };
        timeout(Duration::from_secs(5), async {
            tokio::join!(service, client);
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn local_ipc_frames_reject_invalid_lengths_and_truncated_bodies() {
    for (prefix, data, kind) in [
        (0, &b""[..], ErrorKind::InvalidData),
        (MAX_FRAME_BYTES as u32 + 1, &b""[..], ErrorKind::InvalidData),
        (3, &b"tr"[..], ErrorKind::UnexpectedEof),
        (1, &b"\xff"[..], ErrorKind::InvalidData),
    ] {
        let (client, mut wire) = io::duplex(32);
        let mut connection = Connection::new(Box::new(client)).negotiated();
        wire.write_u32(prefix).await.unwrap();
        wire.write_all(data).await.unwrap();
        wire.shutdown().await.unwrap();
        assert_eq!(connection.recv::<Value>().await.unwrap_err().kind(), kind);
    }
}

#[tokio::test]
async fn local_ipc_resumes_a_partial_read_and_does_not_write_oversized_json() {
    let (client, mut wire) = io::duplex(32);
    let mut connection = Connection::new(Box::new(client)).negotiated();
    wire.write_all(b"\0\0\0\x04tr").await.unwrap();
    assert!(timeout(Duration::ZERO, connection.recv::<bool>())
        .await
        .is_err());
    wire.write_all(b"ue").await.unwrap();
    assert_eq!(connection.recv::<bool>().await.unwrap(), Some(true));
    let too_big = "a".repeat(MAX_FRAME_BYTES);
    assert_eq!(
        connection.send(&too_big).await.unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    connection.send(&false).await.unwrap();
    let mut bytes = [0; 9];
    wire.read_exact(&mut bytes).await.unwrap();
    assert_eq!(&bytes, b"\0\0\0\x05false");
}

#[test]
fn local_ipc_rejects_non_private_state_directories() {
    let root = tempfile::tempdir().unwrap();
    let shared = root.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        Endpoint::new(&shared).err().unwrap().kind(),
        ErrorKind::PermissionDenied
    );
}
