use super::*;
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
};

#[test]
fn voice_preferences_distinguish_first_use_from_a_saved_engine() -> Result<()> {
    let fresh: Config = serde_json::from_str("{}")?;
    #[cfg(target_os = "macos")]
    {
        assert_eq!(fresh.adapter, Adapter::MacOs);
        assert!(fresh.ready(tempfile::tempdir()?.path()));
        assert!(!fresh.allow_apple_online);
    }
    #[cfg(not(target_os = "macos"))]
    assert_eq!(fresh.adapter, Adapter::Whisper);
    for (saved, expected) in [
        (r#"{"cloud":false,"sensevoice":false}"#, Adapter::Whisper),
        (r#"{"cloud":false,"sensevoice":true}"#, Adapter::SenseVoice),
        (r#"{"cloud":true,"sensevoice":false}"#, Adapter::Cloud),
        #[cfg(target_os = "macos")]
        (
            r#"{"macos":true,"allow_apple_online":true}"#,
            Adapter::MacOs,
        ),
    ] {
        let config: Config = serde_json::from_str(saved)?;
        assert_eq!(config.adapter, expected);
        let restored: Config = serde_json::from_slice(&serde_json::to_vec(&config)?)?;
        assert_eq!(restored.adapter, expected);
        #[cfg(target_os = "macos")]
        assert_eq!(restored.allow_apple_online, expected == Adapter::MacOs);
    }
    Ok(())
}

#[test]
fn transcription_sends_mono_pcm_and_vocabulary_only_to_selected_local_endpoint() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/v1/audio/transcriptions", listener.local_addr()?);
    let service = std::thread::spawn(move || -> Result<()> {
        let (mut socket, _) = listener.accept()?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut reader = BufReader::new(&socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            ensure!(reader.read_line(&mut headers)? > 0);
        }
        assert!(headers.starts_with("POST /v1/audio/transcriptions "));
        let headers = headers.to_ascii_lowercase();
        assert!(!headers.contains("authorization:"));
        let len: usize = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse()?;
        let mut body = vec![0; len];
        reader.read_exact(&mut body)?;
        let wav = body.windows(4).position(|w| w == b"RIFF").unwrap();
        let prefix = std::str::from_utf8(&body[..wav])?;
        assert!(prefix.contains("GPUI, Tokio") && prefix.contains("test-model"));
        assert_eq!(&body[wav + 22..wav + 28], &[1, 0, 128, 62, 0, 0]);
        assert_eq!(&body[wav + 40..wav + 48], &[4, 0, 0, 0, 255, 127, 1, 128]);
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"text\":\"GPUI\"}")?;
        Ok(())
    });
    let config = Config {
        adapter: Adapter::Cloud,
        endpoint: url,
        key_env: String::new(),
        cloud_model: "test-model".into(),
        vocabulary: "GPUI, Tokio".into(),
        ..Config::default()
    };
    let text = config.cloud_text(&[1., -1.]);
    service.join().unwrap()?;
    assert_eq!(text?, "GPUI");
    Ok(())
}
